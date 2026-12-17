use std::path::{PathBuf, Path};
use std::sync::Arc;

pub use rusqlite;

use rusqlite::{OpenFlags};


mod types;
pub use types::*;

mod schema;
pub use schema::*;

mod execution;
pub use execution::*;

mod sqlite_util;

#[cfg(test)]
mod tests;

#[derive(Debug)]
pub struct Store {
    path: PathBuf,
    rw_connected: bool,
    store_core: Arc<StoreCore>,
}

#[derive(Debug)]
pub enum InitializationError {
    CannotConnect(rusqlite::Error),
    UnknownSqliteError(rusqlite::Error),
}

#[derive(Debug)]
pub enum ConnectReadOnlyError {
    UnknownSqliteError(rusqlite::Error),
}

#[derive(Debug)]
pub enum ConnectReadWriteError {
    ReadWriteConnectionAlreadyExists,
    UnknownSqliteError(rusqlite::Error),
}

impl Store {
    pub fn new(path: &Path, schema: Schema) -> Result<Self, InitializationError> {
        let mut store = Self {
            path: path.to_path_buf(), rw_connected: false, store_core: Arc::new(StoreCore::new(schema))
        };
        if !path.exists() {
            store.initialize()?;
        }
        
        Ok(store)
    }
    
    fn initialize(&mut self) -> Result<(), InitializationError> {
        // Open a connection for creation and schema setup (CREATE and READ_WRITE flags implied)
        let mut conn = rusqlite::Connection::open(&self.path).map_err(|e| {
            InitializationError::CannotConnect(e)
        })?;
        
        // Initialize or validate schema
        let schema = &(self.store_core.schema);
        let mut schema_initializer = SchemaInitializer::new(&mut conn, &schema);
        schema_initializer.initialize_and_validate()?;
        
        Ok(())
    }
    
    /// Create a read-only connection
    pub fn connect_read_only(&self) -> Result<ReadOnlyConnection, ConnectReadOnlyError> {
        Ok(ReadOnlyConnection::new(
            self.store_core.clone(),
            rusqlite::Connection::open_with_flags(
                &self.path,
                OpenFlags::SQLITE_OPEN_READ_ONLY
            ).map_err(|e| ConnectReadOnlyError::UnknownSqliteError(e))?
        ))
    }
    
    /// Create a read-write connection. Only one read-write connection can ever be created.
    pub fn connect_read_write(&mut self) -> Result<ReadWriteConnection, ConnectReadWriteError> {
        if self.rw_connected {
            Err(ConnectReadWriteError::ReadWriteConnectionAlreadyExists)
        }
        else {
            let conn = rusqlite::Connection::open_with_flags(
                &self.path,
                OpenFlags::SQLITE_OPEN_READ_WRITE
            ).map_err(|e| ConnectReadWriteError::UnknownSqliteError(e))?;
            self.rw_connected = true;
            
            Ok(ReadWriteConnection::new(self.store_core.clone(), conn))
        }
    }
}

/// Internal Store component shared across connections
#[derive(Debug)]
struct StoreCore {
    schema: Schema,
}

impl StoreCore {
    fn new(schema: Schema) -> Self {
        Self { schema }
    }
}
