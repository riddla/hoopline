//! Admin statistics derived from past bookings.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use sqlx::{Row, SqlitePool};

const TOP_LIMIT: usize = 10;

/// One player and the number of consecutive play dates attended.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct StreakEntry {
    pub user_id: i64,
    pub name: String,
    pub streak: usize,
}

/// Returns the top players by current streak of attended play dates.
///
/// A play date is a past slot with at least one confirmed player.
/// Waitlisted players did not attend.
///
/// # Errors
/// Returns an error when querying or decoding bookings fails.
pub(crate) async fn top_streaks(pool: &SqlitePool) -> Result<Vec<StreakEntry>, sqlx::Error> {
    let rows = sqlx::query(
        r"
        SELECT s.id, b.user_id, u.name
        FROM slots s
        JOIN bookings b ON b.slot_id = s.id AND b.is_waitlist = 0
        JOIN users u ON u.id = b.user_id
        WHERE julianday(s.datetime) < julianday(?)
        ORDER BY julianday(s.datetime) DESC, s.id DESC
        ",
    )
    .bind(crate::clock::now().to_rfc3339())
    .fetch_all(pool)
    .await?;

    let mut attendance = Vec::with_capacity(rows.len());
    for row in rows {
        attendance.push((row.try_get(0)?, row.try_get(1)?, row.try_get(2)?));
    }
    Ok(rank(&attendance, TOP_LIMIT))
}

/// Ranks players by consecutive attended slots, counted from the newest slot.
///
/// `attendance` holds `(slot_id, user_id, name)` rows, newest slot first.
/// Players who missed the newest slot have no streak and are left out.
/// Ties sort by name.
fn rank(attendance: &[(i64, i64, String)], limit: usize) -> Vec<StreakEntry> {
    let mut slots: Vec<HashSet<i64>> = Vec::new();
    let mut names: HashMap<i64, &str> = HashMap::new();
    let mut last_slot = None;
    for (slot_id, user_id, name) in attendance {
        if last_slot != Some(*slot_id) {
            slots.push(HashSet::new());
            last_slot = Some(*slot_id);
        }
        if let Some(players) = slots.last_mut() {
            players.insert(*user_id);
        }
        names.insert(*user_id, name);
    }

    let mut entries: Vec<StreakEntry> = names
        .into_iter()
        .filter_map(|(user_id, name)| {
            let streak = slots
                .iter()
                .take_while(|players| players.contains(&user_id))
                .count();
            (streak > 0).then(|| StreakEntry {
                user_id,
                name: name.to_owned(),
                streak,
            })
        })
        .collect();
    entries.sort_by(|a, b| b.streak.cmp(&a.streak).then_with(|| a.name.cmp(&b.name)));
    entries.truncate(limit);
    entries
}

#[cfg(test)]
mod tests {
    use super::{rank, top_streaks};

    fn row(slot: i64, user: i64, name: &str) -> (i64, i64, String) {
        (slot, user, name.to_owned())
    }

    #[test]
    fn missed_play_date_ends_the_streak() {
        // Newest slot 3. Ben missed slot 2, so his streak is 1. Alex has 3.
        let attendance = [
            row(3, 1, "Alex"),
            row(3, 2, "Ben"),
            row(2, 1, "Alex"),
            row(1, 1, "Alex"),
            row(1, 2, "Ben"),
        ];
        let result = rank(&attendance, 10);
        let summary: Vec<_> = result.iter().map(|e| (e.name.as_str(), e.streak)).collect();
        assert_eq!(summary, [("Alex", 3), ("Ben", 1)]);
    }

    #[test]
    fn players_absent_from_newest_slot_have_no_streak() {
        let attendance = [row(2, 1, "Alex"), row(1, 2, "Ben")];
        let result = rank(&attendance, 10);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].name, "Alex");
    }

    #[test]
    fn ties_sort_by_name_and_list_is_limited() {
        let attendance = [row(1, 2, "Ben"), row(1, 1, "Alex"), row(1, 3, "Chris")];
        let result = rank(&attendance, 2);
        let names: Vec<_> = result.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Alex", "Ben"]);
    }

    #[tokio::test]
    async fn top_streaks_counts_past_confirmed_bookings_only() {
        let pool = crate::db::init_pool("sqlite::memory:").await.unwrap();
        sqlx::raw_sql(
            "INSERT INTO users (id, name) VALUES (1, 'Alex'), (2, 'Ben'), (3, 'Chris');
             INSERT INTO slots (id, datetime, venue) VALUES
                (101, '2020-01-01T19:00:00Z', 'V'),
                (102, '2020-01-02T19:00:00Z', 'V'),
                (103, '2099-01-01T19:00:00Z', 'V');
             INSERT INTO bookings (slot_id, user_id, position, is_waitlist) VALUES
                (101, 1, 1, 0), (102, 1, 1, 0), (101, 2, 2, 0),
                (102, 3, 2, 1), (103, 2, 1, 0);",
        )
        .execute(&pool)
        .await
        .unwrap();
        let result = top_streaks(&pool).await.unwrap();
        let summary: Vec<_> = result.iter().map(|e| (e.name.as_str(), e.streak)).collect();
        assert_eq!(summary, [("Alex", 2)]);
    }
}
