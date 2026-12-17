use crate::types::*;

pub fn into_vec<I, X>(it: I) -> Vec<X>
    where I: IntoIterator, I::Item: Into<X>
{
    it.into_iter().map(|item| item.into()).collect()
}


#[derive(Debug)]
pub struct Schema {
    input_tables: Vec<Table>,
    output_tables: Vec<Table>,
    rules: Vec<Rule>,
}

#[derive(Debug)]
pub enum SchemaAccessError {
    InvalidTableName
}

impl Schema {
    pub fn new<IIT, IT, IOT, OT, IR, R>(input_tables: IIT, output_tables: IOT, rules: IR) -> Self
    where
        IIT: IntoIterator<Item = IT>, IOT: IntoIterator<Item = OT>, IR: IntoIterator<Item = R>,
        IT: Into<Table>, OT: Into<Table>, R: Into<Rule>
    {
        Self {
            input_tables: into_vec(input_tables),
            output_tables: into_vec(output_tables),
            rules: into_vec(rules),
        }
    }
    
    pub(crate) fn input_tables(&self) -> &Vec<Table> {
        &self.input_tables
    }
    
    pub(crate) fn input_table(&self, name: &str) -> Result<&Table, SchemaAccessError> {
        self.input_tables.iter().filter(
            |table| table.name() == name
        ).last().ok_or(SchemaAccessError::InvalidTableName)
    }
    
    pub(crate) fn output_tables(&self) -> &Vec<Table> {
        &self.output_tables
    }
    
    pub(crate) fn rules(&self) -> &Vec<Rule> { &self.rules }
}

#[derive(Debug)]
pub struct Table {
    name: String,
    columns: Vec<Column>,
}

impl Table {
    pub fn new<S, CI>(name: S, columns: CI) -> Self
        where S: Into<String>, CI: IntoIterator, CI::Item: Into<Column> {
        Self {
            name: name.into(),
            columns: columns.into_iter().map(|item| item.into()).collect()
        }
    }
    
    pub fn name(&self) -> &str {
        &self.name
    }
    
    pub fn columns(&self) -> &Vec<Column> {
        &self.columns
    }
}


impl<S, CI> From<(S, CI)> for Table
    where S: Into<String>, CI: IntoIterator, CI::Item: Into<Column> {
    fn from(pair: (S, CI)) -> Self {
        Self::new(pair.0, pair.1)
    }
}

#[derive(Debug)]
pub enum ColumnType {
    NewEntity,
    Entity,
    Integer,
    Text,
    UtcDateTime,
}

impl ColumnType {
    pub fn sqlite_affinity(&self) -> &'static str {
        match self {
            ColumnType::NewEntity => "INTEGER NOT NULL",
            ColumnType::Entity => "INTEGER NOT NULL",
            ColumnType::Integer => "INTEGER NOT NULL",
            ColumnType::Text => "TEXT NOT NULL",
            ColumnType::UtcDateTime => "TEXT NOT NULL",
        }
    }
}

#[derive(Debug)]
pub struct Column {
    name: String,
    column_type: ColumnType,
}

impl Column {
    pub fn new<S, T>(name: S, type_: T) -> Self
        where S: Into<String>, T: Into<ColumnType> {
        Self { name: name.into(), column_type: type_.into(), }
    }
    
    pub fn name(&self) -> &str {
        &self.name
    }
    
    pub fn column_type(&self) -> &ColumnType {
        &self.column_type
    }
}

impl<S, T> From<(S, T)> for Column
    where S: Into<String>, T: Into<ColumnType> {
    fn from(pair: (S, T)) -> Column {
        Column::new(pair.0, pair.1)
    }
}

#[derive(Debug, Clone)]
pub struct Rule {
    head_term: Term,
    body_terms: Vec<Term>,
}

impl Rule {
    pub fn new<T, I>(head_term: T, body_terms: I) -> Self
        where T: Into<Term>, I: IntoIterator, I::Item: Into<Term> {
        Self {
            head_term: head_term.into(),
            body_terms: body_terms.into_iter().map(|item| item.into()).collect(),
        }
    }
    
    pub fn head_term(&self) -> &Term {
        &self.head_term
    }
    
    pub fn body_terms(&self) -> &Vec<Term> {
        &self.body_terms
    }
}

impl<T, I> From<(T, I)> for Rule
    where T: Into<Term>, I: IntoIterator, I::Item: Into<Term> {
    fn from(pair: (T, I)) -> Self {
        Self::new(pair.0, pair.1)
    }
}

#[derive(Debug, Clone)]
pub struct Term {
    table_name: String,
    entries: Vec<TermEntry>,
}

impl Term {
    pub fn new<S, I>(table_name: S, entries: I)
                     -> Self
        where S: Into<String>, I: IntoIterator, I::Item: Into<TermEntry> {
        Self {
            table_name: table_name.into(),
            entries: entries.into_iter().map(|item| item.into()).collect(),
        }
    }
    
    pub fn table_name(&self) -> &str {
        &self.table_name
    }
    
    pub fn entries(&self) -> &Vec<TermEntry> {
        &self.entries
    }
}

impl<S, I> From<(S, I)> for Term
    where S: Into<String>, I: IntoIterator, I::Item: Into<TermEntry> {
    fn from(pair: (S, I)) -> Self {
        Self::new(pair.0, pair.1)
    }
}

#[derive(Debug, Clone)]
pub struct TermEntry {
    column_name: String,
    value: TermValue,
}

impl TermEntry {
    pub fn new<S, T>(column_name: S, value: T) -> Self
        where S: Into<String>, T: Into<TermValue> {
        Self {
            column_name: column_name.into(),
            value: value.into(),
        }
    }
    
    pub fn column_name(&self) -> &str {
        &self.column_name
    }
    
    pub fn value(&self) -> &TermValue {
        &self.value
    }
}

impl<S, TV> From<(S, TV)> for TermEntry
    where S: Into<String>, TV: Into<TermValue> {
    fn from(pair: (S, TV)) -> Self {
        Self::new(pair.0, pair.1)
    }
}

#[derive(Debug, Clone)]
pub enum TermValue {
    Variable(String),
    Value(Value),
}

impl<S> From<S> for TermValue
    where S: Into<String> {
    fn from(s: S) -> Self {
        let s: String = s.into();
        if s.starts_with("?") {
            let (_qmark, varname) = s.split_at(1);
            TermValue::Variable(varname.into())
        }
        else {
            TermValue::Value(Value::Text(s))
        }
    }
}
