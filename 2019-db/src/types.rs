use rusqlite::ToSql;
use rusqlite::types::ToSqlOutput;
use std::error::Error;
use std::fmt::{Display, Formatter};
use uuid::Uuid;

pub type EventId = i64;
pub type EntityId = i64;
pub type EntityIdTmp = Uuid;
pub type TransactionSeqNo = u64;
pub type UtcDateTime = chrono::DateTime<chrono::Utc>;

#[derive(Debug, Clone)]
pub enum Value {
    Entity(EntityRef),
    Integer(i64),
    Text(String),
    UtcDateTime(UtcDateTime),
}

impl Value {
    pub fn entity(entity_ref: EntityRef) -> Self {
        Value::Entity(entity_ref)
    }
    
    pub fn integer(value: i64) -> Self {
        Value::Integer(value)
    }
    
    pub fn text<V>(value: V) -> Self where V: Into<String> {
        Value::Text(value.into())
    }
    
    pub fn date_time(value: UtcDateTime) -> Self {
        Value::UtcDateTime(value)
    }
}

#[derive(Debug, Clone)]
pub struct EntityRef(pub(crate) EntityRefPrivate);

impl EntityRef {
    pub(crate) fn new_new(insert_row_index: usize, column_name: String) -> Self {
        Self(EntityRefPrivate::New(
            NewEntityRef {
                insert_row_index,
                column_name,
            }
        ))
    }
    
    pub(crate) fn new_existing(entity_id: EntityId) -> Self {
        Self(EntityRefPrivate::Existing(entity_id))
    }
}

#[derive(Debug, Clone)]
pub(crate) enum EntityRefPrivate {
    New(NewEntityRef),
    Existing(EntityId),
}

#[derive(Debug, Clone)]
pub(crate) struct NewEntityRef {
    insert_row_index: usize,
    column_name: String,
}

impl NewEntityRef {
    pub fn insert_row_index(&self) -> usize { self.insert_row_index }
    
    pub fn column_name(&self) -> &str { &self.column_name }
}

#[derive(Debug)]
pub enum ValueToSqlError {
    UnresolvedEntityRef,
}

impl Display for ValueToSqlError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self)
    }
}

impl Error for ValueToSqlError { }

impl ToSql for Value {
    fn to_sql(&self) -> Result<ToSqlOutput<'_>, rusqlite::Error> {
        match self {
            Value::Entity(entity_ref) => {
                match entity_ref.0 {
                    EntityRefPrivate::New(_) => {
                        Err(rusqlite::Error::ToSqlConversionFailure(Box::new(ValueToSqlError::UnresolvedEntityRef)))
                    },
                    EntityRefPrivate::Existing(entity_id) => {
                        Ok(ToSqlOutput::Owned(rusqlite::types::Value::Integer(entity_id)))
                    }
                }
            },
            Value::Integer(val) => {
                Ok(ToSqlOutput::Owned(rusqlite::types::Value::Integer(*val)))
            },
            Value::Text(val) => {
                Ok(ToSqlOutput::Owned(rusqlite::types::Value::Text(val.clone())))
            },
            Value::UtcDateTime(val) => {
                val.to_sql()
            }
        }
    }
}

