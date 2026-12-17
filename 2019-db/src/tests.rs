use crate::*;

use std::fs::remove_file;
use crate::sqlite_util::*;
use chrono::{DateTime, Utc};

fn new_test_store(path: &str, schema: Schema) -> Store {
    let path = PathBuf::from(path);
    if path.exists() {
        remove_file(&path).expect("Failed to remove existing store");
    }
    Store::new(&path, schema).expect("Failed to create store")
}

#[test]
fn basic_input_output_rule() {
    let filename = "basic_input_output_rule.sqlite";

    // Hacky fake-macro syntax based on From/Into on tuples: saves typing until we have macros
    // (Table::new, Rule::new can actually be left out but I think are cognitively useful)
    let schema = Schema::new(
        // Input tables (relations)
        vec![
            Table::new("input", vec![("col1", ColumnType::Integer), ("col2", ColumnType::Text)]),
        ],
        
        // Output tables (relations)
        vec![
            Table::new("output", vec![("col1", ColumnType::Integer), ("col2", ColumnType::Text)]),
        ],
        
        // Rules
        vec![
            // output(col1 = ?x, col2 = ?y) <- input(col1 = ?x, col2 = ?y)
            Rule::new(
                ("output", vec![("col1", "?x"), ("col2", "?y")]),
                vec![
                    ("input", vec![("col1", "?x"), ("col2", "?y")])
                ]
            )
        ]
    );
    
    // This fake-macro syntax is exactly equivalent to:
//        let schema = Schema::new(
//            vec![
//                Table::new("input", vec![
//                    Column::new("col1", ColumnType::Integer),
//                    Column::new("col2", ColumnType::Text)
//                ])
//            ],
//            vec![
//                Table::new("output", vec![
//                    Column::new("col1", ColumnType::Integer),
//                    Column::new("col2", ColumnType::Text)
//                ])
//            ],
//            vec![
//                // output(col1 = ?x, col2 = ?y) <- input(col1 = ?x, col2 = ?y)
//                Rule::new(
//                    // Head term: must refer to an output table
//                    Term::new("output", vec![
//                        TermEntry::new("col1", TermValue::Variable("x".to_owned())),
//                        TermEntry::new("col2", TermValue::Variable("y".to_owned()))
//                    ]),
//                    // Body terms: arbitrary number of terms from input or output tables
//                    vec![
//                        Term::new("input", vec![
//                            TermEntry::new("col1", TermValue::Variable("x".to_owned())),
//                            TermEntry::new("col2", TermValue::Variable("y".to_owned()))
//                        ]),
//                    ]
//                )
//            ]
//        );
    
    let mut store = new_test_store(filename, schema);
    
    let mut rw_conn = store.connect_read_write().expect("Failed to get RW conn");
    
    // Insert a single input row
    rw_conn.insert(InsertEvent::new_with_row_entries(
        "input", vec![
            RowEntry::new("col1", Value::integer(123)),
            RowEntry::new("col2", Value::text("blahblah")),
        ]
    )).expect("Failed to insert row");
    
    let mut ro_conn = store.connect_read_only().expect("Failed to get RO conn");
    let sqlite_conn = ro_conn.sqlite_connection();
    
    // Validate the existence and value of the input and output rows
    for table_name in &["input", "output"] {
        // Exactly 1 row in each table
        eprintln!("Checking {}", table_name);
        assert_eq!(sqlite_conn.row_count(table_name).unwrap(), 1);
        
        // Row values
        sqlite_conn.query_row(
            &format!("SELECT col1, col2, _iter_state FROM {};", table_name),
            rusqlite::NO_PARAMS,
            |row| {
                assert_eq!(row.column_count(), 3);
                
                let col1: i64 = row.get(0).unwrap();
                assert_eq!(col1, 123);
                
                let col2: String = row.get(1).unwrap();
                assert_eq!(col2, "blahblah");
                
                let iter_state: IterationState = row.get(2).unwrap();
                assert_eq!(iter_state, IterationState::Final);
                
                Ok(())
            }
        ).expect(&format!("Failed to query {} table", table_name));
    }
}

#[test]
fn ancestors() {
    let filename = "ancestors.sqlite";

    // Hacky fake-macro syntax based on From/Into on tuples: saves typing until we have macros
    // (Table::new, Rule::new can actually be left out but I think are cognitively useful)
    let schema = Schema::new(
        // Input tables (relations)
        vec![
            Table::new("IsParent", vec![("parent", ColumnType::Text), ("child", ColumnType::Text)]),
        ],
    
        // Output tables (relations)
        vec![
            Table::new("IsAncestor", vec![("ancestor", ColumnType::Integer), ("descendant", ColumnType::Text)]),
        ],
    
        // Rules
        vec![
            // IsAncestor(ancestor = ?p, descendant = ?c) <- IsParent(parent = ?p, child = ?c)
            Rule::new(
                ("IsAncestor", vec![("ancestor", "?p"), ("descendant", "?c")]),
                vec![
                    ("IsParent", vec![("parent", "?p"), ("child", "?c")])
                ]
            ),
            // IsAncestor(ancestor = ?a, descendant = ?c) <-
            // IsAncestor(ancestor = ?a, descendant = ?d), IsParent(parent = ?d, child = ?c)
            Rule::new(
                ("IsAncestor", vec![("ancestor", "?a"), ("descendant", "?c")]),
                vec![
                    ("IsAncestor", vec![("ancestor", "?a"), ("descendant", "?d")]),
                    ("IsParent", vec![("parent", "?d"), ("child", "?c")])
                ]
            )
        ]
    );

    let mut store = new_test_store(filename, schema);

    let mut rw_conn = store.connect_read_write().expect("Failed to get RW conn");

    // Insert some rows: Alice parent of Bob, Bob parent of Carol
    rw_conn.insert(InsertEvent::new_with_row_entries("IsParent", vec![
        RowEntry::new("parent", Value::Text("Alice".to_string())),
        RowEntry::new("child", Value::Text("Bob".to_string())),
    ])).expect("Failed to insert row");
    rw_conn.insert(InsertEvent::new_with_row_entries("IsParent", vec![
        RowEntry::new("parent", Value::Text("Bob".to_string())),
        RowEntry::new("child", Value::Text("Carol".to_string())),
    ])).expect("Failed to insert row");

    let mut ro_conn = store.connect_read_only().expect("Failed to get RO conn");
    let sqlite_conn = ro_conn.sqlite_connection();

    // Validate input rows
    {
        let mut stmt = sqlite_conn.prepare("SELECT * FROM IsParent").unwrap();
        let results: Vec<_> = stmt.query_map(rusqlite::NO_PARAMS, |row| {
            let parent: String = row.get(0).unwrap();
            let child: String = row.get(1).unwrap();
    
            Ok((parent, child))
        }).expect("Failed to query input table").map(|result_x| {
            match result_x {
                Ok(x) => x,
                Err(_) => { panic!() },
            }
        }).collect();
        
        assert_eq!(results.len(), 2);
        assert_eq!(results[0], ("Alice".to_string(), "Bob".to_string()));
        assert_eq!(results[1], ("Bob".to_string(), "Carol".to_string()));
    }

    // Validate output rows
    {
        let mut stmt = sqlite_conn.prepare("SELECT * FROM IsAncestor").unwrap();
        let results: Vec<_> = stmt.query_map(rusqlite::NO_PARAMS, |row| {
            let parent: String = row.get(0).unwrap();
            let child: String = row.get(1).unwrap();
        
            Ok((parent, child))
        }).expect("Failed to query input table").map(|result_x| {
            match result_x {
                Ok(x) => x,
                Err(_) => { panic!() },
            }
        }).collect();
        
        assert_eq!(results.len(), 3);
        assert_eq!(results[0], ("Alice".to_string(), "Bob".to_string()));
        assert_eq!(results[1], ("Bob".to_string(), "Carol".to_string()));
        assert_eq!(results[2], ("Alice".to_string(), "Carol".to_string()));
    }
}

#[test]
fn new_entity() {
    let filename = "new_entity.sqlite";
    
    let schema = Schema::new(
        // Input tables (relations)
        vec![
            ("NewMessage", vec![("entity", ColumnType::NewEntity)]),
        ],

        // Output tables (relations)
        Vec::<Table>::new(),

        // Rules
        Vec::<Rule>::new(),
    );

    let mut store = new_test_store(filename, schema);

    let mut rw_conn = store.connect_read_write().expect("Failed to get RW conn");

    // Insert a single row
    rw_conn.insert(InsertEvent::new_with_row_entries(
        "NewMessage", Vec::<RowEntry>::new(),
    )).expect("Failed to insert row");

    // Validate input rows
    let mut ro_conn = store.connect_read_only().expect("Failed to get RO conn");
    let sqlite_conn = ro_conn.sqlite_connection();
    
    sqlite_conn.query_row(
        "SELECT entity FROM NewMessage;", rusqlite::NO_PARAMS, |row| {
            assert_eq!(row.column_count(), 1);

            let entity_id: i64 = row.get(0).unwrap();
            assert_eq!(entity_id, 1);

            Ok(())
        }
    ).expect("Failed to query NewMessage table");
}

#[test]
fn new_entity_with_ref() {
    let filename = "new_entity_with_ref.sqlite";
    
    let schema = Schema::new(
        // Input tables (relations)
        vec![
            ("NewMessage", vec![("entity", ColumnType::NewEntity)]),
            ("MessageRef", vec![("entity", ColumnType::Entity)]),
        ],
        
        // Output tables (relations)
        Vec::<Table>::new(),
        
        // Rules
        Vec::<Rule>::new(),
    );
    
    let mut store = new_test_store(filename, schema);
    
    let mut rw_conn = store.connect_read_write().expect("Failed to get RW conn");
    
    // Insert event with two rows: one with a new entity, and one with a reference to it
    let mut event = InsertEvent::new();
    let new_message_row = event.add_row("NewMessage");
    let message_ref_row = event.add_row("MessageRef");
    let new_entity_ref = event.new_entity_ref_for_row_column(new_message_row, "entity");
    event.add_entry_for_row(message_ref_row, "entity", Value::Entity(new_entity_ref));
    
    rw_conn.insert(event).expect("Failed to insert event");
    
    // Validate input rows
    let mut ro_conn = store.connect_read_only().expect("Failed to get RO conn");
    let sqlite_conn = ro_conn.sqlite_connection();
    
    sqlite_conn.query_row(
        "SELECT entity FROM NewMessage;", rusqlite::NO_PARAMS, |row| {
            assert_eq!(row.column_count(), 1);
            
            let entity_id: i64 = row.get(0).unwrap();
            assert_eq!(entity_id, 1);
            
            Ok(())
        }
    ).expect("Failed to query NewMessage table");

    sqlite_conn.query_row(
        "SELECT entity FROM MessageRef;", rusqlite::NO_PARAMS, |row| {
            assert_eq!(row.column_count(), 1);
        
            let entity_id: i64 = row.get(0).unwrap();
            assert_eq!(entity_id, 1);
        
            Ok(())
        }
    ).expect("Failed to query MessageRef table");
}


#[test]
fn join_on_event() {
    let filename = "join_on_event.sqlite";
    
    let schema = Schema::new(
        // Input tables (relations)
        vec![
            ("Input", vec![("col1", ColumnType::Integer)]),
        ],
        
        // Output tables (relations)
        vec![
            ("Output", vec![
                ("col1", ColumnType::Integer),
                ("utc_time", ColumnType::UtcDateTime)
            ]),
        ],
        
        // Rules
        vec![
            Rule::new(
                ("Output", vec![
                    ("col1", "?col1"),
                    ("utc_time", "?utc_time"),
                ]),
                vec![
                    ("Input", vec![("col1", "?col1"), ("_event_id", "?event_id")]),
                    ("_Event", vec![("id", "?event_id"), ("utc_time", "?utc_time")])
                ]
            )
        ],
    );
    
    let mut store = new_test_store(filename, schema);
    
    let mut rw_conn = store.connect_read_write().expect("Failed to get RW conn");
    
    // We'll check that the extracted timestamp is after this one, which should be true
    // as long as things take longer than 0.5 ms
    let time_before_insert = Utc::now();
    
    // Insert event with one input row
    let mut event = InsertEvent::new_with_row_entries(
        "Input", vec![RowEntry::new("col1", Value::integer(1234))]
    );
    rw_conn.insert(event).expect("Failed to insert event");
    
    let mut ro_conn = store.connect_read_only().expect("Failed to get RO conn");
    let sqlite_conn = ro_conn.sqlite_connection();
    
    // Validate input row
    sqlite_conn.query_row(
        "SELECT col1 FROM Input;", rusqlite::NO_PARAMS, |row| {
            assert_eq!(row.column_count(), 1);
            
            let col1: i64 = row.get(0).unwrap();
            assert_eq!(col1, 1234);
            
            Ok(())
        }
    ).expect("Failed to query Input table");
    
    // Validate output row
    sqlite_conn.query_row(
        "SELECT col1, utc_time FROM Output;", rusqlite::NO_PARAMS, |row| {
            assert_eq!(row.column_count(), 2);
            
            let col1: i64 = row.get(0).unwrap();
            assert_eq!(col1, 1234);
            
            let utc_time: DateTime<Utc> = row.get(1).unwrap();
            assert!(time_before_insert < utc_time);
            
            Ok(())
        }
    ).expect("Failed to query Output table");
}
