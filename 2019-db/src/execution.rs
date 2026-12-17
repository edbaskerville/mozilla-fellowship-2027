use std::collections::BTreeMap;
use crate::schema::*;
use crate::types::*;
use rusqlite::ToSql;
use rusqlite::types::{ToSqlOutput, FromSql, ValueRef, FromSqlError};
use crate::{InitializationError, StoreCore};
use crate::sqlite_util::{sqlite_quote, RusqliteConnectionExt};
use std::sync::Arc;
use std::iter::repeat;
use unindent::unindent;
use std::cell::{RefCell, RefMut};

pub(crate) struct SchemaInitializer<'a, 'b> {
    conn: &'a mut rusqlite::Connection,
    schema: &'b Schema,
}

impl<'a, 'b> SchemaInitializer<'a, 'b> {
    pub(crate) fn new(conn: &'a mut rusqlite::Connection, schema: &'b Schema) -> Self {
        Self { conn, schema }
    }
    
    pub(crate) fn initialize_and_validate(&mut self) -> Result<(), InitializationError> {
        if !self.is_initialized()? {
            self.initialize()?;
        }
        self.validate()?;
        
        Ok(())
    }
    
    fn is_initialized(&mut self) -> Result<bool, InitializationError> {
        self.conn.table_exists("meta").map_err(|e| InitializationError::UnknownSqliteError(e))
    }
    
    fn initialize(&mut self) -> Result<(), InitializationError> {
        let schema = self.schema;
    
        // Initialize events table
        self.conn.execute(
            &unindent(&format!(
                "CREATE TABLE _Event (
                    id INTEGER PRIMARY KEY,
                    utc_time TEXT DEFAULT (strftime('%Y-%m-%dT%H:%M:%f', 'now')),
                    _iter_state INTEGER NOT NULL DEFAULT ({})
                )",
                IterationState::Input.as_i64()
            )),
            rusqlite::NO_PARAMS
        ).map_err(|e| InitializationError::UnknownSqliteError(e)).expect("blah");
        
        // Initialize entities table
        self.conn.execute("CREATE TABLE _Entity (id INTEGER PRIMARY KEY)", rusqlite::NO_PARAMS).map_err(|e| {
            InitializationError::UnknownSqliteError(e)
        })?;
        
        // Initialize all input tables and output tables
        for table in schema.input_tables().iter().chain(schema.output_tables().iter()) {
            self.initialize_table(table)?;
        }
        
        Ok(())
    }
    
    fn initialize_table(&mut self, table: &Table) -> Result<(), InitializationError> {
        // Start with column specifications from Table
        let mut col_spec_pieces = table.columns().iter().map(|col| {
            format!(
                "{name} {affinity}",
                name = sqlite_quote(col.name()),
                affinity = col.column_type().sqlite_affinity()
            )
        }).collect::<Vec<_>>();
        
        // Add _iter_state column for rules engine iteration state machine
        // TODO: evaluate if this would be better handled via temp tables during iteration
        col_spec_pieces.push(format!(
            "_iter_state INTEGER NOT NULL DEFAULT ({})",
            IterationState::Input.as_i64()
        ));
        
        // Add _event_id and _row_index to map back to originating event
        col_spec_pieces.push("_event_id INTEGER".to_string());
        col_spec_pieces.push("_row_index INTEGER".to_string());
        col_spec_pieces.push("FOREIGN KEY(_event_id) REFERENCES _Event(id)".to_string());
        
        // Add on a unique constraint for all columns
        col_spec_pieces.push(
            format!("UNIQUE ({})", table.columns().iter().map(
                |col| sqlite_quote(col.name())
            ).collect::<Vec<_>>().join(", ")
            )
        );
        
        let query_str = format!(
            "CREATE TABLE {table_name} ({col_spec});",
            table_name = sqlite_quote(table.name()),
            col_spec = col_spec_pieces.join(", ")
        );
        
        eprintln!("{}", query_str);
        self.conn.execute(&query_str, rusqlite::NO_PARAMS).map_err(|e| {
            InitializationError::UnknownSqliteError(e)
        })?;
        
        Ok(())
    }
    
    fn validate(&mut self) -> Result<(), InitializationError> {
        // Validate that the schema satisfies these constraints:
        // - Table names are strings other than those of built-in tables (_Entity and _Event)
        //  (TODO: relax this leaky implementation requirement)
        // - Each table has a unique name
        // - Column names are strings other than built-in columns (_event_id and _iteration_state)
        //   (TODO: relax this leaky implementation requirement)
        // - Rule head terms have valid input table names, and body terms have valid input or output table names
        // - Head terms contain exactly one term for each column in the table
        // - Logic variables in head terms appear in at least one body term
        // - All term entries have valid column names
        // - Term entries containing static values have types that match their corresponding columns
        // - Each logic variable is bound to columns of the same type
        
        // Some of these things could clearly be done at construction, or compile, time.
        // TODO: move as many of these constraints as possible into the construction APIs/internal structure of Schema
        
        Ok(())
    }
}

#[derive(Debug)]
pub struct ReadWriteConnection {
    store_core: Arc<StoreCore>,
    conn: rusqlite::Connection,
}

#[derive(Debug)]
pub enum InsertError {
    UnknownSqliteError(rusqlite::Error),
    InvalidInputTableName(usize, String),
    InvalidTypeForColumn(InsertErrorColumn),
    ValueProvidedForNewEntityColumn(InsertErrorColumn),
    NoValueProvidedForColumn(InsertErrorColumn),
    MultipleValuesProvidedForColumn(InsertErrorColumn),
}

#[derive(Debug)]
pub struct InsertErrorColumn {
    row_index: usize,
    table_name: String,
    column_name: String,
}

impl InsertErrorColumn {
    pub fn new(row_index: usize, table_name: String, column_name: String) -> Self {
        Self { row_index, table_name, column_name }
    }
}

impl ReadWriteConnection {
    pub(crate) fn new(store_core: Arc<StoreCore>, conn: rusqlite::Connection) -> Self {
        Self { store_core, conn }
    }
    
    pub fn sqlite_connection(&mut self) -> &mut rusqlite::Connection {
        &mut self.conn
    }
    
    pub fn insert(&mut self, event: InsertEvent) -> Result<(), InsertError> {
        let transaction = self.conn.transaction().map_err(|e|
            InsertError::UnknownSqliteError(e)
        )?;
        
        let inserter = Inserter {
            store_core: self.store_core.clone(),
            transaction: transaction,
        };
        inserter.insert(event)?;
        
        Ok(())
    }
}

#[derive(Debug)]
pub struct Inserter<'a> {
    store_core: Arc<StoreCore>,
    transaction: rusqlite::Transaction<'a>,
}

impl<'a> Inserter<'a> {
    pub fn insert(mut self, event: InsertEvent) -> Result<(), InsertError> {
        // (1) Insert event into database
        let event_id = self.insert_event()?;
        
        // (2) Insert new entities into database and get maps of entity IDs
        let new_entity_maps = event.rows.iter().map(
            |row| self.insert_new_entities(row)
        ).collect::<Result<_, _>>()?;
        
        // (3) Actually insert rows, resolving against new entity maps
        for row in &event.rows {
            self.insert_row(event_id, row, &new_entity_maps)?;
        }
        
        // Run rules engine until all output rows have been generated
        self.run_rules_engine()?;
        
        self.transaction.commit().map_err(|e| InsertError::UnknownSqliteError(e))?;
        
        Ok(())
    }
    
    fn insert_event(&mut self) -> Result<EventId, InsertError> {
        self.transaction.execute(
            "INSERT INTO _Event DEFAULT VALUES;", rusqlite::NO_PARAMS
        ).map_err(|e| InsertError::UnknownSqliteError(e)
        )?;
        Ok(self.transaction.last_insert_rowid())
    }
    
    fn insert_new_entities(&mut self, row: &InsertRow) -> Result<BTreeMap<String, EntityId>, InsertError> {
        let table = self.store_core.schema.input_table(row.table_name()).map_err(|_| {
            InsertError::InvalidInputTableName(row.index, row.table_name().to_string())
        })?;
        
        let mut map = BTreeMap::new();
        for c in table.columns() {
            if let ColumnType::NewEntity = c.column_type() {
                self.transaction.execute(
                    "INSERT INTO _Entity DEFAULT VALUES;", rusqlite::NO_PARAMS
                ).map_err(|e|
                    InsertError::UnknownSqliteError(e)
                )?;
                map.insert(c.name().to_string(), self.transaction.last_insert_rowid());
            }
        }
        Ok(map)
    }
    
    fn insert_row(&mut self, event_id: EventId, row: &InsertRow, new_entity_maps: &Vec<BTreeMap<String, EntityId>>)
     -> Result<(),
    InsertError> {
        let store_core = self.store_core.clone();
        
        let table_name = row.table_name().to_string();
        let table = store_core.schema.input_table(&table_name).map_err(|_| {
            InsertError::InvalidInputTableName(row.index, table_name.clone())
        })?;
        
        let column_names: Vec<_> = table.columns().iter().map(
            |column| column.name().to_string()
        ).chain(
            vec!["_event_id".to_string(), "_row_index".to_string()].into_iter()
        ).collect();
        let column_values: Vec<_> = self.extract_column_values(
            table, row, new_entity_maps
        )?.into_iter().chain(
            vec![Value::Integer(event_id), Value::Integer(row.index as i64)].into_iter()
        ).collect();
        
        let insert_sql = format!(
            "INSERT INTO {table_name} ({column_names}) VALUES ({qmarks})",
            table_name = sqlite_quote(&table_name),
            column_names = column_names.iter().map(
                |column_name| sqlite_quote(&column_name)
            ).collect::<Vec<_>>().join(", "),
            qmarks = repeat("?").take(
                table.columns().len() + 2
            ).collect::<Vec<_>>().join(", ")
        );
        eprintln!("{}", insert_sql);
    
        // Insert row with values
        self.transaction.execute(
            &insert_sql,
            column_values,
        ).map_err(|e| {
            InsertError::UnknownSqliteError(e)
        })?;
        
        Ok(())
    }
    
    fn extract_column_values(
        &mut self, table: &Table, row: &InsertRow, new_entity_maps: &Vec<BTreeMap<String, EntityId>>
    ) -> Result<Vec<Value>, InsertError> {
        // Retrieve a fully resolved value for every column in the table
        let column_result_values: Vec<_> = table.columns().iter().map(|column| {
            // Get all values for this column
            let values: Vec<_> = row.entries().iter().filter(
                |entry| entry.column_name() == column.name()
            ).map(|entry| {
                entry.value().clone()
            }).collect();
        
            // Extract a single value (or an error) for this column, resolving against new entities if necessary
            if let ColumnType::NewEntity = column.column_type() {
                // Handle new entities
                if values.len() > 0 {
                    // The presence of a value for a NewEntity column is an error
                    Err(InsertError::ValueProvidedForNewEntityColumn(
                        InsertErrorColumn::new(row.index, table.name().to_string(), column.name().to_string())
                    ))
                }
                else {
                    // Load entity reference from new_entity_maps
                    Ok(Value::Entity(EntityRef::new_existing(
                        *(new_entity_maps[row.index].get(column.name()).expect("Bug: no entity ID for new entity"))
                    )))
                }
            }
            else {
                // Handle all other types
                if values.len() == 0 {
                    // The absence of a value for a non-NewEntity column is an error
                    Err(InsertError::NoValueProvidedForColumn(
                        InsertErrorColumn::new(row.index, table.name().to_string(), column.name().to_string())
                    ))
                }
                else if values.len() > 1 {
                    // More than one provided value is an error
                    Err(InsertError::MultipleValuesProvidedForColumn(
                        InsertErrorColumn::new(row.index, table.name().to_string(), column.name().to_string())
                    ))
                }
                else {
                    // Check the value type and resolve entity references
                    match column.column_type() {
                        ColumnType::NewEntity => {
                            unreachable!()
                        },
                        ColumnType::Entity => {
                            if let Value::Entity(entity_ref) = values[0].clone() {
                                match entity_ref.0 {
                                    EntityRefPrivate::New(new_entity_ref) => {
                                        // Resolve against newly created entity ID
                                        Ok(Value::Entity(EntityRef::new_existing(
                                            *(new_entity_maps[
                                                new_entity_ref.insert_row_index()
                                            ].get(new_entity_ref.column_name()).expect(
                                                "Bug: invalid existing entity ref"
                                            ))
                                        )))
                                    },
                                    EntityRefPrivate::Existing(entity_id) => {
                                        // Just use provided entity ID
                                        Ok(Value::Entity(EntityRef::new_existing(entity_id)))
                                    }
                                }
                            }
                            else {
                                Err(InsertError::InvalidTypeForColumn(
                                    InsertErrorColumn::new(
                                        row.index, table.name().to_string(), column.name().to_string()
                                    )
                                ))
                            }
                        },
                        ColumnType::Integer => {
                            if let Value::Integer(_) = values[0] {
                                Ok(values[0].clone())
                            }
                            else {
                                Err(InsertError::InvalidTypeForColumn(
                                    InsertErrorColumn::new(
                                        row.index, table.name().to_string(), column.name().to_string()
                                    )
                                ))
                            }
                        },
                        ColumnType::Text => {
                            if let Value::Text(_) = values[0] {
                                Ok(values[0].clone())
                            }
                            else {
                                Err(InsertError::InvalidTypeForColumn(
                                    InsertErrorColumn::new(
                                        row.index, table.name().to_string(), column.name().to_string()
                                    )
                                ))
                            }
                        },
                        ColumnType::UtcDateTime => {
                            if let Value::UtcDateTime(_) = values[0] {
                                Ok(values[0].clone())
                            }
                            else {
                                Err(InsertError::InvalidTypeForColumn(
                                    InsertErrorColumn::new(
                                        row.index, table.name().to_string(), column.name().to_string()
                                    )
                                ))
                            }
                        },
                    }
                }
            }
        }).collect();
        
        if column_result_values.iter().any(|rv| rv.is_err()) {
            // If there are any errors, return the first one
            for result_val in column_result_values {
                match result_val {
                    Err(e) => {
                        return Err(e);
                    },
                    _ => {}
                }
            }
            unreachable!()
        }
        else {
            // Otherwise return all collected values
            Ok(column_result_values.iter().map(|result_val| {
                match result_val {
                    Ok(val) => val.clone(),
                    _ => unreachable!()
                }
            }).collect())
        }
    }
    
    fn run_rules_engine(&mut self) -> Result<(), InsertError> {
        while self.iterate_rules_engine()? { }
        Ok(())
    }
    
    fn iterate_rules_engine(&mut self) -> Result<bool, InsertError> {
        eprintln!("STARTING ITERATION...");
        self.produce_output_rows()?;
        Ok(self.advance_row_state()?)
    }
    
    fn produce_output_rows(&mut self) -> Result<(), InsertError> {
        let store_core = self.store_core.clone();
        for rule in store_core.schema.rules() {
            self.run_rule(rule)?;
        }
        Ok(())
    }
    
    fn advance_row_state(&mut self) -> Result<bool, InsertError> {
        let store_core = self.store_core.clone();
        let mut new_input_rows = false;
        
        for table in store_core.schema.input_tables().iter().chain(
            store_core.schema.output_tables().iter()
        ) {
            new_input_rows |= self.advance_row_state_for_table(table)?;
        }
        
        // Manual iteration state update for _Event table
        self.transaction.execute(
            "UPDATE _Event SET _iter_state = ? WHERE _iter_state = ?",
            &[IterationState::Final, IterationState::Input]
        ).map_err(|e| InsertError::UnknownSqliteError(e))?;
        
        Ok(new_input_rows)
    }
    
    fn advance_row_state_for_table(&mut self, table: &Table) -> Result<bool, InsertError> {
        eprintln!("Advancing {}", table.name());
        
        let mut update_stmt = self.transaction.prepare(&format!(
            "UPDATE {} SET _iter_state = ? WHERE _iter_state = ?",
            sqlite_quote(table.name())
        )).map_err(|e| InsertError::UnknownSqliteError(e))?;
        
        // Move Input rows into Final state
        update_stmt.execute(
            &[IterationState::Final, IterationState::Input]
        ).map_err(|e| InsertError::UnknownSqliteError(e))?;
        
        // Move Output rows into Input state
        let n_new_input_rows = update_stmt.execute(
            &[IterationState::Input, IterationState::Output]
        ).map_err(|e| InsertError::UnknownSqliteError(e))?;
        
        Ok(n_new_input_rows > 0)
    }
    
    fn run_rule(&mut self, rule: &Rule) -> Result<(), InsertError> {
        self.run_rule_with_input_terms_recursive(rule, rule.body_terms().clone(), Vec::new())?;
        
        Ok(())
    }
    
    fn run_rule_with_input_terms_recursive(
        &mut self, rule: &Rule, body_terms: Vec<Term>, input_terms: Vec<InputTermAssignment>
    ) -> Result<(), InsertError> {
        if body_terms.len() == 0 {
            if input_terms.iter().any(|x| x.is_input) {
                self.run_rule_with_input_terms(rule, input_terms)?;
            }
        }
        else {
            for is_input in &[false, true] {
                let new_term = body_terms[0].clone();
                let new_body_terms: Vec<Term> = body_terms[1..].iter().map(|term| term.clone()).collect();
                
                let mut new_input_terms = input_terms.clone();
                new_input_terms.push(InputTermAssignment {
                    term: new_term,
                    is_input: *is_input
                });
                
                self.run_rule_with_input_terms_recursive(rule, new_body_terms, new_input_terms)?;
            }
        }
        
        Ok(())
    }
    
    fn run_rule_with_input_terms(
        &mut self, rule: &Rule, input_terms: Vec<InputTermAssignment>
    ) -> Result<(), InsertError> {
        eprintln!("run_rule_with_input_terms: {:?}", input_terms);
        
        // First occurrence of each variable in term bodies
        // var_name -> (term index, colname)
        let mut var_map: BTreeMap<String, (usize, String)> = BTreeMap::new();
        
        // Information needed to construct WHERE terms for subsequent occurrences:
        // ((subsequent (term index, colname), first (term index, colname))
        let mut join_info: Vec<((usize, String), (usize, String))> = Vec::new();
        
        // Information to construct WHERE terms to match literal values:
        // (term index, colname, value)
        let mut match_val_info: Vec<(usize, String, Value)> = Vec::new();
        
        // Go through each body term to compile all info for WHERE terms
        // (both joins and literal values)
        for (i, term) in rule.body_terms().iter().enumerate() {
            for entry in term.entries() {
                match entry.value() {
                    TermValue::Variable(var_name) => {
                        if !var_map.contains_key(var_name) {
                            var_map.insert(var_name.into(), (i, entry.column_name().into()));
                        }
                        else {
                            join_info.push(((i, entry.column_name().into()), var_map[var_name].clone()));
                        }
                    },
                    TermValue::Value(val) => {
                        match_val_info.push((i, entry.column_name().into(), val.clone()));
                    }
                }
            }
        }
        
        eprintln!("join_info: {:?}", join_info);
        
        // Query-local name for each table in body terms
        let mut table_names = Vec::new();
        let mut table_counts: BTreeMap<String, usize> = BTreeMap::new();
        
        for term in rule.body_terms() {
            // TODO: a simple counter struct would be good here
            if table_counts.contains_key(term.table_name()) {
                table_counts.insert(term.table_name().into(), table_counts[term.table_name()] + 1);
            }
            else {
                table_counts.insert(term.table_name().into(), 1);
            }
            table_names.push(format!("{}_{}", term.table_name(), table_counts[term.table_name()]));
        }
        
        // Construct FROM args
        let from_args: Vec<_> = rule.body_terms().iter().enumerate().map(|(i, term)| {
            format!("{} AS {}", sqlite_quote(term.table_name()), sqlite_quote(&table_names[i]))
        }).collect();
        eprintln!("from_args: {:?}", from_args);
        
        // Construct SELECT args & vals
        let mut select_args = Vec::new();
        let mut select_vals = Vec::new();
        for entry in rule.head_term().entries() {
            match entry.value() {
                TermValue::Variable(var_name) => {
                    let (term_index, col_name) = var_map[var_name].clone();
                    select_args.push(
                        format!("{}.{}", sqlite_quote(&table_names[term_index]), sqlite_quote(&col_name))
                    );
                }
                TermValue::Value(val) => {
                    select_args.push("?".into());
                    select_vals.push(val.clone());
                }
            }
        }
        select_args.push("?".into());
        eprintln!("select_args: {:?}", select_args);
        
        // Construct WHERE args
        let where_args: Vec<_> = join_info.iter().map(|((i, col_name_i), (j, col_name_j))| {
            format!(
                "{}.{} = {}.{}",
                sqlite_quote(&table_names[*i]), col_name_i,
                sqlite_quote(&table_names[*j]), col_name_j
            )
        }).chain(
            match_val_info.iter().map(|(i, col_name, _)| {
                format!("{}.{} = ?", sqlite_quote(&table_names[*i]), sqlite_quote(col_name))
            })
        ).chain(
            table_names.iter().map(|table_name| {
                format!("{}.{} = ?", sqlite_quote(table_name), sqlite_quote("_iter_state"))
            })
        ).collect();
        eprintln!("where_args: {:?}", where_args);
        
        // Construct WHERE vals
        let mut where_vals: Vec<_> = match_val_info.iter().map(|(_i, _col_name, val)| {
            val.clone()
        }).chain(
            table_names.iter().enumerate().map(|(i, _)| {
                if input_terms[i].is_input {
                    IterationState::Input
                }
                else {
                    IterationState::Final
                }.into()
            })
        ).collect();
        eprintln!("where_vals: {:?}", where_vals);
        
        // Construct SQL
        let query_sql = unindent(&format!(
            "
                INSERT OR IGNORE INTO
                    {head_table}
                    ({head_col_names}, _iter_state)
                SELECT
                    {select_args}
                FROM
                    {from_args}
                WHERE
                    {where_args}
            ",
            head_table = sqlite_quote(rule.head_term().table_name()),
            head_col_names = rule.head_term().entries().iter().map(
                |entry| sqlite_quote(entry.column_name())
            ).collect::<Vec<String>>().join(", "),
            select_args = select_args.join(", "),
            from_args = from_args.join(", "),
            where_args = if where_args.len() == 0 { "1".to_owned() } else { where_args.join(" AND ") },
        ));
        eprintln!("{}", query_sql);
        
        // Construct all SQL param vals
        let mut sql_vals: Vec<Value> = Vec::new();
        sql_vals.append(&mut select_vals);
        sql_vals.push(IterationState::Output.into());
        sql_vals.append(&mut where_vals);
        eprintln!("{:?}", sql_vals);
        
        // Execute!
        self.transaction.execute(&query_sql, &sql_vals).map_err(|e| InsertError::UnknownSqliteError(e))?;
        
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct InputTermAssignment {
    term: Term,
    is_input: bool,
}

#[derive(Debug)]
pub struct ReadOnlyConnection {
    // TODO: Should actually wrap a *SQLite transaction*, not a connection, to provide to
    // in order to ensure
    store_core: Arc<StoreCore>,
    conn: RefCell<rusqlite::Connection>,
}

impl ReadOnlyConnection {
    pub(crate) fn new(store_core: Arc<StoreCore>, conn: rusqlite::Connection) -> Self {
        Self { store_core, conn: RefCell::new(conn) }
    }
    
    pub fn sqlite_connection(&self) -> RefMut<rusqlite::Connection> {
        self.conn.borrow_mut()
    }
    
    // pub fn query(q: Query) -> QueryResultsIterator
    // (?id, ?body) <- Event(id = ?id, timestamp = ?t, peer_id = 23423), SendMessage(id = ?id, body = ?body)
    //
}

#[derive(Debug)]
pub struct InsertEvent {
    rows: Vec<InsertRow>,
}

pub type InsertRowRef = usize;

impl InsertEvent {
    pub fn new() -> Self {
        Self {
            rows: Vec::new(),
        }
    }
    
    pub fn new_with_row_entries<S, IE, E>(table_name: S, entries: IE) -> Self
        where S: Into<String>, IE: IntoIterator<Item = E>, E: Into<RowEntry> {
        let mut event = InsertEvent::new();
        event.add_row_with_entries(table_name, entries);
        event
    }
    
    pub fn add_row<TN: Into<String>>(&mut self, table_name: TN) -> InsertRowRef {
        self.rows.push(InsertRow::new(self.rows.len(), table_name.into()));
        self.rows.last().unwrap().index
    }
    
    pub fn add_row_with_entries<S, IE, E>(&mut self, table_name: S, entries: IE) -> InsertRowRef
        where S: Into<String>, IE: IntoIterator<Item = E>, E: Into<RowEntry> {
        self.rows.push(InsertRow::new_with_entries(self.rows.len(), table_name.into(), into_vec(entries)));
        self.rows.last().unwrap().index
    }
    
    pub fn add_entry_for_row<CN, V>(&mut self, row_index: InsertRowRef, column_name: CN, value: V)
    where CN: Into<String>, V: Into<Value> {
        self.rows[row_index].add_entry(column_name, value);
    }
    
    pub fn new_entity_ref_for_row_column<CN>(&self, row_index: InsertRowRef, column_name: CN) -> EntityRef
    where CN: Into<String> {
        self.rows[row_index].new_entity_ref_for_column(column_name)
    }
}

#[derive(Debug)]
struct InsertRow {
    index: usize,
    table_name: String,
    entries: Vec<RowEntry>,
}

impl InsertRow {
    pub fn add_entry<CN, V>(&mut self, column_name: CN, value: V) where CN: Into<String>, V: Into<Value> {
        self.entries.push(RowEntry::new(column_name, value));
    }
    
    pub fn new_entity_ref_for_column<CN>(&self, column_name: CN) -> EntityRef where CN: Into<String> {
        EntityRef::new_new(self.index, column_name.into())
    }
    
    fn new(index: usize, table_name: String) -> Self {
        Self {
            index,
            table_name,
            entries: Vec::new(),
        }
    }
    
    fn new_with_entries(index: usize, table_name: String, entries: Vec<RowEntry>) -> Self {
        Self {
            index,
            table_name: table_name.into(),
            entries: into_vec(entries),
        }
    }
    
    fn table_name(&self) -> &str {
        &self.table_name
    }
    
    fn entries(&self) -> &Vec<RowEntry> {
        &self.entries
    }
}

#[derive(Debug)]
pub struct RowEntry {
    column_name: String,
    value: Value,
}

impl RowEntry {
    pub fn new<CN, V>(column_name: CN, value: V) -> Self
        where CN: Into<String>, V: Into<Value> {
        Self {
            column_name: column_name.into(),
            value: value.into(),
        }
    }
    
    fn column_name(&self) -> &str {
        &self.column_name
    }
    
    fn value(&self) -> &Value {
        &self.value
    }
}

impl<CN, V> From<(CN, V)> for RowEntry
where CN: Into<String>, V: Into<Value> {
    fn from(pair: (CN, V)) -> Self {
        Self::new(pair.0, pair.1)
    }
}


#[derive(Debug, PartialEq)]
pub(crate) enum IterationState {
    Input,
    Output,
    Final,
}

impl IterationState {
    pub fn as_i64(&self) -> i64 {
        match self {
            IterationState::Input => 0,
            IterationState::Output => 1,
            IterationState::Final => 2,
        }
    }
}

impl Into<Value> for IterationState {
    fn into(self) -> Value {
        Value::integer(self.as_i64())
    }
}

impl ToSql for IterationState {
    fn to_sql(&self) -> Result<ToSqlOutput<'_>, rusqlite::Error> {
        Ok(ToSqlOutput::Owned(rusqlite::types::Value::Integer(
            self.as_i64()
        )))
    }
}

impl FromSql for IterationState {
    fn column_result(value: ValueRef<'_>) -> Result<Self, FromSqlError> {
        match value {
            ValueRef::Integer(val) => match val {
                0 => Ok(Self::Input),
                1 => Ok(Self::Output),
                2 => Ok(Self::Final),
                _ => Err(FromSqlError::OutOfRange(val)),
            },
            _ => Err(FromSqlError::InvalidType),
        }
    }
}
