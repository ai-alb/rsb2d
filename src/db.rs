//! One SQLite file, `%APPDATA%\rsb2d\rsb2d.db`: the settings.

use std::path::PathBuf;

use rusqlite::{params, Connection, OptionalExtension};

pub struct Db(Connection);

impl Db {
    /// The folder of the database file.
    pub fn folder() -> PathBuf {
        std::env::var_os("APPDATA").map_or_else(|| PathBuf::from("."), PathBuf::from).join("rsb2d")
    }

    pub fn open() -> Result<Db, String> {
        let dir = Db::folder();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let c = Connection::open(dir.join("rsb2d.db")).map_err(|e| e.to_string())?;
        c.execute_batch("CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL)").map_err(|e| e.to_string())?;
        Ok(Db(c))
    }

    pub fn setting(&self, key: &str) -> rusqlite::Result<Option<String>> {
        self.0.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional()
    }

    /// Writes all of `pairs` or none of them, with one write to the disk.
    pub fn set_settings(&self, pairs: &[(&str, &str)]) -> rusqlite::Result<()> {
        // dropped without `commit` = rolled back
        let change = self.0.unchecked_transaction()?;
        for (key, value) in pairs {
            self.set_setting(key, value)?;
        }
        change.commit()
    }

    pub fn set_setting(&self, key: &str, value: &str) -> rusqlite::Result<()> {
        self.0.execute("INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = ?2", params![key, value])?;
        Ok(())
    }
}
