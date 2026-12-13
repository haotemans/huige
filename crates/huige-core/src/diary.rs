//! User-written local diary. Deliberately not an Agent tool or conversation source.
use rusqlite::{Connection, OptionalExtension, params};
use std::{fs, io, path::Path, time::Duration};

pub const MAX_CHARS: usize = 12_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub day: String,
    pub body: String,
    pub revision: i64,
}

pub struct Diary(Connection);

impl Diary {
    pub fn open(data_root: &Path) -> io::Result<Self> {
        let dir = data_root.join("history");
        fs::create_dir_all(&dir)?;
        let db = Connection::open(dir.join("yuntuan-diary.sqlite")).map_err(io::Error::other)?;
        db.busy_timeout(Duration::from_secs(1))
            .map_err(io::Error::other)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS diary (
                day TEXT PRIMARY KEY NOT NULL,
                body TEXT NOT NULL,
                revision INTEGER NOT NULL CHECK(revision > 0)
            ) WITHOUT ROWID;",
        )
        .map_err(io::Error::other)?;
        Ok(Self(db))
    }

    pub fn today(&self) -> io::Result<String> {
        self.0
            .query_row("SELECT date('now', 'localtime')", [], |r| r.get(0))
            .map_err(io::Error::other)
    }

    pub fn days(&self) -> io::Result<Vec<String>> {
        let mut stmt = self
            .0
            .prepare("SELECT day FROM diary ORDER BY day DESC")
            .map_err(io::Error::other)?;
        let rows = stmt.query_map([], |r| r.get(0)).map_err(io::Error::other)?;
        rows.collect::<Result<_, _>>().map_err(io::Error::other)
    }

    pub fn load(&self, day: &str) -> io::Result<Option<Entry>> {
        self.validate_day(day)?;
        self.0
            .query_row(
                "SELECT body, revision FROM diary WHERE day = ?1",
                [day],
                |r| {
                    Ok(Entry {
                        day: day.to_owned(),
                        body: r.get(0)?,
                        revision: r.get(1)?,
                    })
                },
            )
            .optional()
            .map_err(io::Error::other)
    }

    /// Compare and save atomically. None is an explicit claim that this day has no saved entry.
    pub fn save(&self, day: &str, body: &str, expected: Option<i64>) -> io::Result<Entry> {
        self.validate_day(day)?;
        if body.trim().is_empty() || body.contains('\0') || body.chars().count() > MAX_CHARS {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "日记正文须为 1–12000 字，且不能只含空白",
            ));
        }
        let (changed, revision) = match expected {
            Some(old) => {
                let next = old
                    .checked_add(1)
                    .filter(|_| old > 0)
                    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "无效的日记版本"))?;
                (self.0.execute("UPDATE diary SET body = ?1, revision = ?2 WHERE day = ?3 AND revision = ?4",
                    params![body, next, day, old]), next)
            }
            None => (
                self.0.execute(
                    "INSERT INTO diary(day, body, revision) VALUES(?1, ?2, 1)
                ON CONFLICT(day) DO NOTHING",
                    params![day, body],
                ),
                1,
            ),
        };
        if changed.map_err(io::Error::other)? != 1 {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "这篇日记已被另一个窗口更新",
            ));
        }
        Ok(Entry {
            day: day.to_owned(),
            body: body.to_owned(),
            revision,
        })
    }

    fn validate_day(&self, day: &str) -> io::Result<()> {
        let digits = day.len() == 10
            && day.bytes().enumerate().all(|(i, b)| {
                if i == 4 || i == 7 {
                    b == b'-'
                } else {
                    b.is_ascii_digit()
                }
            });
        let valid = digits
            && self
                .0
                .query_row("SELECT coalesce(date(?1, '+0 days') = ?1, 0)", [day], |r| {
                    r.get::<_, bool>(0)
                })
                .map_err(io::Error::other)?;
        if valid {
            Ok(())
        } else {
            Err(io::Error::new(io::ErrorKind::InvalidInput, "日期无效"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reloads_unicode_updates_and_sorted_days_from_the_selected_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let db = Diary::open(root).unwrap();
        assert_eq!(db.load(&db.today().unwrap()).unwrap(), None);
        let first = db.save("2024-02-29", "初稿 ☁\n留白  ", None).unwrap();
        db.save("2024-03-01", "第二天", None).unwrap();
        db.save(&first.day, "分镜完成\n下次接着画", Some(first.revision))
            .unwrap();
        drop(db);
        let db = Diary::open(root).unwrap();
        assert_eq!(db.days().unwrap(), ["2024-03-01", "2024-02-29"]);
        let new = db.load("2024-02-29").unwrap().unwrap();
        assert_eq!(new.revision, 2);
        assert_eq!(new.body, "分镜完成\n下次接着画");
        assert!(
            Diary::open(&root.join("other-data"))
                .unwrap()
                .days()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn refuses_create_and_edit_conflicts_between_connections() {
        let dir = tempfile::tempdir().unwrap();
        let a = Diary::open(dir.path()).unwrap();
        let b = Diary::open(dir.path()).unwrap();
        let day = "2026-12-13";
        let original = a.save(day, "首稿", None).unwrap();
        assert_eq!(
            b.save(day, "别的草稿", None).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        a.save(day, "已更新", Some(original.revision)).unwrap();
        assert_eq!(
            b.save(day, "过期修改", Some(original.revision))
                .unwrap_err()
                .kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(b.load(day).unwrap().unwrap().body, "已更新");
    }

    #[test]
    fn invalid_dates_or_content_never_create_or_replace_an_entry() {
        let dir = tempfile::tempdir().unwrap();
        let db = Diary::open(dir.path()).unwrap();
        for day in ["2023-02-29", "2026-02-30", "12-13", "2026-13-01"] {
            assert_eq!(
                db.save(day, "日记", None).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
        let original = db.save("2026-12-13", "原稿", None).unwrap();
        for body in ["  \n", "a\0b", &"云".repeat(MAX_CHARS + 1)] {
            assert_eq!(
                db.save(&original.day, body, Some(original.revision))
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput
            );
        }
        assert_eq!(db.load(&original.day).unwrap(), Some(original));
    }
}
