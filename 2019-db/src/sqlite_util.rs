pub fn sqlite_quote(s: &str) -> String {
    format!("\"{}\"", s.replace("\"", "\"\""))
}

pub(crate) trait RusqliteConnectionExt {
    fn table_exists(&mut self, table_name: &str) -> rusqlite::Result<bool>;
    fn row_count(&mut self, table_name: &str) -> rusqlite::Result<i64>;
}

impl RusqliteConnectionExt for rusqlite::Connection {
    fn table_exists(&mut self, table_name: &str) -> rusqlite::Result<bool> {
        self.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?;")?
            .exists(&[table_name])
    }
    
    fn row_count(&mut self, table_name: &str) -> rusqlite::Result<i64> {
        self.query_row::<i64, _, _>(
            &format!("SELECT COUNT(*) FROM {}", sqlite_quote(table_name)),
            rusqlite::NO_PARAMS,
            |row| row.get(0)
        )
    }
}
