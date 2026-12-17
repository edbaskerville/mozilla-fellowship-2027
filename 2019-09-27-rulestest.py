#!/usr/bin/env python3

import os
import sqlite3
from collections import OrderedDict, Counter

STATE_INPUT = 0
STATE_OUTPUT = 1
STATE_FINAL = 2

def make_nonempty_subsets(n):
    for i, subset in enumerate(make_subsets(n)):
        if i > 0:
            yield subset

def make_subsets(n):
    if n == 0:
        yield ()
    else:
        for subset in make_subsets(n - 1):
            yield subset + (False,)
            yield subset + (True,)

class Database:
    def __init__(self, filename):
        self.conn = sqlite3.connect(filename)
        self.tables = {}
        self.rules = []
    
    def close(self):
        self.conn.close()
    
    def add_table(self, name, *colnames):
        table = Table(name, colnames)
        
        self.tables[name] = table
        
        self.execute(
            '''CREATE TABLE {} (
                {}, _state NOT NULL,
                UNIQUE ({})
            )'''.format(
                name,
                ', '.join('{} NOT NULL'.format(colname) for colname in colnames),
                ', '.join(colnames)
            )
        )
    
    def add_rule(self, head_tablename, head_values, *body_terms_raw):
        head_term = Term(self.tables[head_tablename], head_values)
        body_terms = [Term(self.tables[tn], vals) for tn, vals in body_terms_raw]
        
        self.rules.append(Rule(head_term, body_terms))
    
    def load_facts(self, *facts):
        self.load_input_facts(facts)
        
        more_coming = True
        while more_coming:
            self.produce_output_facts()
            self.commit()
            self.print_db()
            more_coming = self.advance_facts()
            self.commit()
        
        self.commit()
    
    def load_input_facts(self, facts):
        for fact in facts:
            tablename, dct = fact
            self.insert_input(tablename, dct)
    
    def produce_output_facts(self):
        # Unoptimized: just execute all rules
        for rule in self.rules:
            self.run_rule(rule)
    
    def advance_facts(self):
        rowcount = 0
        for name in self.tables:
            self.execute(
                'UPDATE {} SET _state = ? WHERE _state = ?'.format(name),
                (STATE_FINAL, STATE_INPUT)
            )
            self.print_db()
            cur = self.execute(
                'UPDATE {} SET _state = ? WHERE _state = ?'.format(name),
                (STATE_INPUT, STATE_OUTPUT)
            )
            rowcount += cur.rowcount
            self.print_db()
        
        return rowcount > 0
    
    def run_rule(self, rule):
        input_tables = [term.table for term in rule.body_terms]
        
        for input_term_subset in make_nonempty_subsets(len(rule.body_terms)):
            self.run_rule_with_input_terms(rule, input_term_subset)
    
    def run_rule_with_input_terms(self, rule, input_term_subset):
        # first occurence of each variable in term bodies;
        # stored as (term index, colname)
        first_var_occur_dict = {} 
        
        # for subsequent occurrences of variables:
        # information needed to construct WHERE term:
        # ((subsequent (term index, colname), first (term index, colname))
        join_info = []
        
        # matches on values
        matchval_info = []
        
        # Go through each body term to compile all info for WHERE terms
        # (both joins and literal values)
        for i, term in enumerate(rule.body_terms):
            for k, v in term.vals.items():
                if isinstance(v, Var):
                    varname = v.name
                    if varname not in first_var_occur_dict:
                        first_var_occur_dict[varname] = (i, k)
                    else:
                        join_info.append((
                            (i, k),
                            first_var_occur_dict[varname]
                        ))
                else:
                    matchval_info.append(
                        (i, k, v)
                    )
        
        # Query-local name for each table in body terms
        table_names = []
        table_counts = Counter()
        for term in rule.body_terms:
            table_counts[term.table.name] += 1
            table_names.append('{}_{}'.format(term.table.name, table_counts[term.table.name]))
        
        # FROM terms
        from_terms = [
            '{} AS {}'.format(
                term.table.name,
                table_names[i]
            )
            for i, term in enumerate(rule.body_terms)
        ]
        
        # SELECT terms
        select_terms = []
        select_values = []
        for k, v in rule.head_term.vals.items():
            if isinstance(v, Var):
                termindex, colname = first_var_occur_dict[v.name]
                select_terms.append(
                    '{}.{}'.format(table_names[termindex], colname)
                )
            else:
                select_terms.append('?')
                select_values.append(v)
        
        # WHERE terms
        where_terms = [
            '{}.{} = {}.{}'.format(
                table_names[i], colname_i,
                table_names[j], colname_j
            )
            for ((i, colname_i), (j, colname_j)) in join_info
        ] + [
            '{}.{} = ?'.format(table_names[i], colname)
            for i, colname, val in matchval_info
        ] + [
            '{}._state = ?'.format(table_name)
            for table_name in table_names
        ]
        where_values = [
            val for i, colname, val in matchval_info
        ] + [
            STATE_INPUT if input_term_subset[i] else STATE_FINAL
            for i in range(len(table_names))
        ]
        
        # compile query
        sql_query = '''
            INSERT OR IGNORE INTO
                {}
            SELECT
                {}, ?
            FROM
                {}
            WHERE
                {}
        ;'''.format(
            rule.head_term.table.name,
            ', '.join(select_terms),
            ', '.join(from_terms),
            ' AND '.join(where_terms) if len(where_terms) > 0 else '1'
        )
        print(sql_query)
        
        all_values = select_values + [STATE_OUTPUT] + where_values
        print('values:', all_values)
        
        self.execute(sql_query, all_values)
        self.print_db()
    
    def insert_input(self, tablename, dct):
        dct2 = OrderedDict(dct)
        dct2['_state'] = STATE_INPUT
        self.insert(tablename, dct2)
    
    def insert(self, tablename, dct, suffix = ''):
        colnames, values = zip(*dct.items())
        
        self.execute(
            'INSERT OR IGNORE INTO {}{} ({}) VALUES ({})'.format(
                tablename, suffix,
                ', '.join(colnames),
                ', '.join(('?',) * len(values))
            ),
            values
        )
    
    def execute(self, sql, values = None):
        print(sql)
        if values is not None:
            print('values: ', values)
        args = [] if values is None else [values]
        return self.conn.execute(sql, *args)
    
    def commit(self):
        print('COMMIT')
        self.conn.commit()
    
    def print_db(self):
        print('DATABASE DUMP...')
        print()
        for tblname, sql in self.conn.execute(
            'SELECT name, sql FROM sqlite_master WHERE type="table"'
        ):  
            c = self.conn.execute(
                'SELECT * FROM {}'.format(tblname)
            )
            print(tblname, [d[0] for d in c.description])
            
            for row in c:
                print(' ', row)
            print()
        print('END DATABASE DUMP...')
        print()

class Table:
    def __init__(self, name, *colnames):
        self.name = name
        self.colnames = list(colnames)
        self.colname_index = { (colname, i) for i, colname in enumerate(colnames) }

class Var:
    def __init__(self, name):
        self.name = name
    
    def __eq__(self, other):
        return self.name == other.name

class Rule:
    def __init__(self, head_term, body_terms):
        self.head_term = head_term
        self.body_terms = body_terms
        
class Term:
    def __init__(self, table, vals):
        self.table = table
        self.vals = vals

def main():
    if os.path.exists('db.sqlite'):
        os.remove('db.sqlite')
    
    db = Database('db.sqlite')
    setup_tables(db)
    
    load_facts_1(db)
    
    db.close()

def setup_tables(db):
    db.add_table('IsParent', 'parent', 'child')
    db.add_table('IsAncestor', 'ancestor', 'descendant')
    db.add_table('Attribute', 'person', 'attrname', 'attrval')
    
    db.add_rule(
        'IsAncestor',
        { 'ancestor' : Var('P'), 'descendant' : Var('C') },
        ( 'IsParent', { 'parent' : Var('P'), 'child' : Var('C') } )
    )
    
    db.add_rule(
        'IsAncestor',
        { 'ancestor' : Var('P'), 'descendant' : Var('D') },
        ( 'IsParent', { 'parent' : Var('P'), 'child' : Var('C') } ),
        ( 'IsAncestor', { 'ancestor' : Var('C'), 'descendant' : Var('D') })
    )
    
    db.add_rule(
        'Attribute',
        { 'person' : Var('P'), 'attrname' : 'is_ancestor', 'attrval' : True },
        ( 'IsAncestor', { 'ancestor' : Var('P') } )
    )

def load_facts_1(db):
    db.load_facts(
        ('IsParent', { 'parent' : 'alice', 'child' : 'bob' }),
        ('IsParent', { 'parent' : 'bob', 'child' : 'carol' }),
    )

def load_facts_2(db):
    pass

if __name__ == '__main__':
    main()
