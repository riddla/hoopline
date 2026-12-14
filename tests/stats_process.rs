//! Checks the streak stats token in an isolated application process.

use std::{process::Stdio, time::Duration};

use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
    time::timeout,
};

async fn start(database_url: &str, token: Option<&str>) -> (Child, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_hoopline"));
    command
        .env("DATABASE_URL", database_url)
        .env("PORT", "0")
        .env("PREVIEW_SAMPLE", "0")
        .env_remove("HOOPLINE_TEST_NOW")
        .env_remove("STATS_API_TOKEN")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(token) = token {
        command.env("STATS_API_TOKEN", token);
    }
    let mut child = command.spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let address = timeout(Duration::from_secs(15), async {
        while let Some(line) = lines.next_line().await.unwrap() {
            if let Some(address) = line.strip_prefix("HOOPLINE_LISTENING=") {
                return address.replace("0.0.0.0", "127.0.0.1");
            }
        }
        panic!("application did not start");
    })
    .await
    .expect("startup timed out");
    (child, format!("http://{address}/api/stats/streaks"))
}

async fn status(client: &reqwest::Client, url: &str, token: Option<&str>) -> u16 {
    let mut request = client.get(url);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    request.send().await.unwrap().status().as_u16()
}

#[tokio::test]
async fn streaks_require_the_configured_bearer_token() {
    let directory = tempfile::tempdir().unwrap();
    let database_url = format!(
        "sqlite://{}",
        directory.path().join("stats.sqlite").display()
    );
    let pool = hoopline::db::init_pool(&database_url).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO users (id, name) VALUES (1, 'Alex'), (2, 'Ben');
         INSERT INTO slots (id, datetime, venue) VALUES
            (101, '2020-01-01T19:00:00Z', 'V'),
            (102, '2020-01-02T19:00:00Z', 'V');
         INSERT INTO bookings (slot_id, user_id, position, is_waitlist) VALUES
            (101, 1, 1, 0), (102, 1, 1, 0), (101, 2, 2, 0);",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();

    let (unconfigured, url) = start(&database_url, None).await;
    assert_eq!(status(&client, &url, Some("secret")).await, 403);
    drop(unconfigured);

    let (_configured, url) = start(&database_url, Some("secret")).await;
    assert_eq!(status(&client, &url, None).await, 403);
    assert_eq!(status(&client, &url, Some("wrong")).await, 403);
    let body: serde_json::Value = serde_json::from_str(
        &client
            .get(&url)
            .bearer_auth("secret")
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        body,
        serde_json::json!([{ "user_id": 1, "name": "Alex", "streak": 2 }])
    );
}
