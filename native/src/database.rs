//! Keeps what sites store with IndexedDB. The rules are in `web/database.js`. This side keeps the
//! records in order, lets transactions wait for each other, and can undo them.
//!
//! Keys arrive as text that sorts in the same way as the keys. No key is the start of another
//! one, and they never contain `END`. An index holds its own key, followed by the record's.

use boa_engine::object::builtins::JsArray;
use boa_engine::object::{FunctionObjectBuilder, JsObject};
use boa_engine::{
    Context, JsArgs, JsData, JsNativeError, JsResult, JsString, JsValue, NativeFunction, Source,
    js_string,
};
use boa_gc::{Finalize, Trace};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::rc::Rc;
use std::sync::{LazyLock, Mutex, MutexGuard};

type Key = Vec<u16>;

/// Comes after everything that can be in a key.
const END: u16 = 0xFFFF;
/// What one site may store, in bytes.
const MOST: usize = 200 << 20;

static SHELF: LazyLock<Mutex<Shelf>> = LazyLock::new(Mutex::default);

/// The databases of all sites.
#[derive(Default)]
struct Shelf {
    databases: HashMap<Name, Database>,
    running: HashMap<u32, Transaction>,
    sizes: HashMap<String, usize>,
    last: u32,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Name {
    site: String,
    name: String,
}

#[derive(Default)]
struct Database {
    /// Its version, stores and indexes. Only `web/database.js` looks inside.
    schema: String,
    tables: HashMap<u32, Table>,
    indexes: HashMap<u32, BTreeMap<Key, Key>>,
    connections: usize,
}

struct Table {
    records: BTreeMap<Key, Record>,
    /// The next number for records without a key.
    next: f64,
}

struct Record {
    value: String,
    /// Where indexes mention it.
    entries: Vec<(u32, Key)>,
}

struct Transaction {
    name: Name,
    scope: Scope,
    undo: Vec<Undo>,
}

enum Scope {
    Read(Vec<String>),
    Write(Vec<String>),
    /// Changes the database itself, so nothing else may run.
    All,
}

/// How to take back one change.
enum Undo {
    Create,
    Schema(String),
    Record(u32, Key, Option<Record>),
    Next(u32, f64),
    Table(u32, Option<Table>),
    Index(u32, Option<BTreeMap<Key, Key>>),
    Entry(u32, Key),
}

impl Scope {
    fn allows(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Read(_), Self::Read(_)) => true,
            (Self::All, _) | (_, Self::All) => false,
            (Self::Read(some) | Self::Write(some), Self::Read(more) | Self::Write(more)) => {
                !some.iter().any(|store| more.contains(store))
            }
        }
    }
}

impl Record {
    fn size(&self, key: &Key) -> usize {
        let entries = self.entries.iter().map(|(_, entry)| entry.len() * 2);
        self.value.len() + key.len() * 2 + entries.sum::<usize>()
    }
}

impl Database {
    /// Puts a record in place of the one that is there, which it returns.
    fn swap(&mut self, table: u32, key: &Key, new: Option<Record>) -> Option<Record> {
        let records = &mut self.tables.get_mut(&table)?.records;
        let old = records.remove(key);
        for (index, entry) in old.iter().flat_map(|old| &old.entries) {
            if let Some(index) = self.indexes.get_mut(index) {
                index.remove(entry);
            }
        }
        if let Some(new) = new {
            for (index, entry) in &new.entries {
                if let Some(index) = self.indexes.get_mut(index) {
                    index.insert(entry.clone(), key.clone());
                }
            }
            records.insert(key.clone(), new);
        }
        old
    }

    fn undo(&mut self, change: Undo) {
        match change {
            Undo::Create => {}
            Undo::Schema(old) => self.schema = old,
            Undo::Record(table, key, old) => drop(self.swap(table, &key, old)),
            Undo::Next(table, old) => {
                if let Some(table) = self.tables.get_mut(&table) {
                    table.next = old;
                }
            }
            Undo::Table(id, old) => match old {
                Some(table) => drop(self.tables.insert(id, table)),
                None => drop(self.tables.remove(&id)),
            },
            Undo::Index(id, old) => match old {
                Some(index) => drop(self.indexes.insert(id, index)),
                None => drop(self.indexes.remove(&id)),
            },
            Undo::Entry(index, entry) => {
                if let Some(index) = self.indexes.get_mut(&index) {
                    index.remove(&entry);
                }
            }
        }
    }

    /// Whether a unique index already has this key for another record.
    fn taken(&self, index: u32, key: &[u16], primary: &Key) -> bool {
        let Some(index) = self.indexes.get(&index) else {
            return false;
        };
        let mut found = index.range(key.to_vec()..after(key));
        found.any(|(_, other)| other != primary)
    }

    fn size(&self) -> usize {
        let records = self.tables.values().flat_map(|table| &table.records);
        records.map(|(key, record)| record.size(key)).sum()
    }
}

impl Shelf {
    fn database(&mut self, transaction: u32) -> JsResult<(&mut Transaction, &mut Database)> {
        let transaction = self.running.get_mut(&transaction);
        let transaction = transaction.ok_or_else(|| wrong("this transaction is over"))?;
        let database = self.databases.get_mut(&transaction.name);
        Ok((transaction, database.ok_or_else(|| wrong("no database"))?))
    }

    fn finish(&mut self, transaction: u32, keep: bool) {
        let Some(Transaction { name, undo, .. }) = self.running.remove(&transaction) else {
            return;
        };
        if keep {
            return;
        }
        let created = matches!(undo.first(), Some(Undo::Create));
        if let Some(database) = self.databases.get_mut(&name) {
            for change in undo.into_iter().rev() {
                database.undo(change);
            }
            if created {
                // Connections still count, so the name has to stay for them.
                database.schema.clear();
            }
        }
        self.measure(&name.site);
    }

    fn measure(&mut self, site: &str) {
        let own = self.databases.iter().filter(|(name, _)| name.site == site);
        let size = own.map(|(_, database)| database.size()).sum();
        self.sizes.insert(site.to_owned(), size);
    }

    fn disconnect(&mut self, name: &Name) {
        if let Some(database) = self.databases.get_mut(name) {
            database.connections = database.connections.saturating_sub(1);
            if database.connections == 0 && database.schema.is_empty() {
                self.databases.remove(name);
            }
        }
    }
}

/// What one page or worker uses. Others get it back when the page closes.
#[derive(Default)]
struct Visitor {
    transactions: RefCell<Vec<u32>>,
    connections: RefCell<Vec<Name>>,
}

impl Drop for Visitor {
    fn drop(&mut self) {
        let mut shelf = shelf();
        for transaction in self.transactions.take() {
            shelf.finish(transaction, false);
        }
        for name in self.connections.take() {
            shelf.disconnect(&name);
        }
    }
}

#[derive(Trace, Finalize, JsData)]
struct Holder(#[unsafe_ignore_trace] Rc<Visitor>);

fn visitor(context: &mut Context) -> Rc<Visitor> {
    if let Some(holder) = context.get_data::<Holder>() {
        return Rc::clone(&holder.0);
    }
    let visitor = Rc::new(Visitor::default());
    context.insert_data(Holder(Rc::clone(&visitor)));
    visitor
}

/// Empties every database. Pages that have one open can go on with an empty one.
pub fn clear() {
    let mut shelf = shelf();
    let shelf = &mut *shelf;
    shelf.databases.retain(|_, database| {
        for table in database.tables.values_mut() {
            table.records.clear();
        }
        for index in database.indexes.values_mut() {
            index.clear();
        }
        database.connections > 0
    });
    // Nor may a transaction that fails bring anything back.
    for change in shelf.running.values_mut().flat_map(|one| &mut one.undo) {
        match change {
            Undo::Record(_, _, old) => *old = None,
            Undo::Table(_, Some(table)) => table.records.clear(),
            Undo::Index(_, Some(index)) => index.clear(),
            _ => {}
        }
    }
    shelf.sizes.clear();
}

fn shelf() -> MutexGuard<'static, Shelf> {
    SHELF.lock().expect("no panics while held")
}

fn after(key: &[u16]) -> Key {
    let mut key = key.to_vec();
    key.push(END);
    key
}

fn wrong(message: &'static str) -> boa_engine::JsError {
    JsNativeError::typ().with_message(message).into()
}

fn number(arguments: &[JsValue], at: usize, context: &mut Context) -> JsResult<u32> {
    arguments.get_or_undefined(at).to_u32(context)
}

fn text(arguments: &[JsValue], at: usize, context: &mut Context) -> JsResult<String> {
    let text = arguments.get_or_undefined(at).to_string(context)?;
    Ok(text.to_std_string_lossy())
}

fn key(value: &JsValue, context: &mut Context) -> JsResult<Key> {
    Ok(value.to_string(context)?.to_vec())
}

fn name(arguments: &[JsValue], context: &mut Context) -> JsResult<Name> {
    Ok(Name {
        site: text(arguments, 0, context)?,
        name: text(arguments, 1, context)?,
    })
}

fn list(value: &JsValue, context: &mut Context) -> JsResult<Vec<JsValue>> {
    let list = value.as_object().ok_or_else(|| wrong("not a list"))?;
    let list = JsArray::from_object(list.clone())?;
    let length = list.length(context)?;
    (0..length).map(|at| list.get(at, context)).collect()
}

fn letters(key: &[u16]) -> JsValue {
    JsString::from(key).into()
}

/// The part of a store or index that a script asks for: table, index or 0, from, to.
fn part(arguments: &[JsValue], context: &mut Context) -> JsResult<Option<(u32, u32, Range<Key>)>> {
    let (table, index) = (
        number(arguments, 1, context)?,
        number(arguments, 2, context)?,
    );
    let from = key(arguments.get_or_undefined(3), context)?;
    let to = key(arguments.get_or_undefined(4), context)?;
    // An empty range the wrong way round would be a panic.
    Ok((from < to).then_some((table, index, from..to)))
}

/// Records in order, as position, key and value for each.
fn collect(arguments: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut found = Vec::new();
    if let Some((table, index, range)) = part(arguments, context)? {
        let most = number(arguments, 5, context)? as usize;
        let backwards = arguments.get_or_undefined(6).to_boolean();
        let values = arguments.get_or_undefined(7).to_boolean();
        let transaction = number(arguments, 0, context)?;
        let mut shelf = shelf();
        let (_, database) = shelf.database(transaction)?;
        let Some(table) = database.tables.get(&table) else {
            return Err(wrong("no such store"));
        };
        let mut take = |position: &Key, key: &Key| {
            let value = values.then(|| table.records.get(key)).flatten();
            let value = value.map(|record| JsString::from(record.value.as_str()).into());
            found.extend([letters(position), letters(key), value.unwrap_or_default()]);
        };
        if index == 0 {
            let records = table.records.range(range);
            if backwards {
                records.rev().take(most).for_each(|(key, _)| take(key, key));
            } else {
                records.take(most).for_each(|(key, _)| take(key, key));
            }
        } else if let Some(index) = database.indexes.get(&index) {
            let entries = index.range(range);
            if backwards {
                let entries = entries.rev().take(most);
                entries.for_each(|(entry, key)| take(entry, key));
            } else {
                let entries = entries.take(most);
                entries.for_each(|(entry, key)| take(entry, key));
            }
        }
    }
    Ok(JsArray::from_iter(found, context).into())
}

/// Returns 0, or what went wrong: 1 the key exists, 2 a unique index has it, 3 no space.
fn put(arguments: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let (transaction, table) = (
        number(arguments, 0, context)?,
        number(arguments, 1, context)?,
    );
    let key = key(arguments.get_or_undefined(2), context)?;
    let value = text(arguments, 3, context)?;
    let only_new = arguments.get_or_undefined(4).to_boolean();
    let mut entries = Vec::new();
    let mut unique = Vec::new();
    // Index, whether it is unique, and the key there.
    let given = list(arguments.get_or_undefined(5), context)?;
    for [index, is_unique, entry] in given.as_chunks::<3>().0 {
        let mut whole = entry.to_string(context)?.to_vec();
        let index = index.to_u32(context)?;
        if is_unique.to_boolean() {
            unique.push((index, whole.clone()));
        }
        whole.extend(&key);
        entries.push((index, whole));
    }
    let record = Record { value, entries };

    let mut shelf = shelf();
    let (Transaction { name, .. }, database) = shelf.database(transaction)?;
    let site = name.site.clone();
    let Some(Table { records, .. }) = database.tables.get(&table) else {
        return Err(wrong("no such store"));
    };
    let old = records.get(&key);
    if only_new && old.is_some() {
        return Ok(1.into());
    }
    let old = old.map_or(0, |old| old.size(&key));
    let taken = |(index, entry): &(u32, Key)| database.taken(*index, entry, &key);
    if unique.iter().any(taken) {
        return Ok(2.into());
    }
    let size = shelf.sizes.entry(site).or_default();
    let next = (*size + record.size(&key)).saturating_sub(old);
    if next > MOST {
        return Ok(3.into());
    }
    *size = next;
    let (transaction, database) = shelf.database(transaction)?;
    let old = database.swap(table, &key, Some(record));
    transaction.undo.push(Undo::Record(table, key, old));
    Ok(0.into())
}

fn begin(arguments: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let name = name(arguments, context)?;
    let mut stores = Vec::new();
    for store in list(arguments.get_or_undefined(2), context)? {
        stores.push(store.to_string(context)?.to_std_string_lossy());
    }
    let scope = match number(arguments, 3, context)? {
        0 => Scope::Read(stores),
        1 => Scope::Write(stores),
        _ => Scope::All,
    };
    let mut shelf = shelf();
    let mut others = shelf.running.values().filter(|other| other.name == name);
    if !others.all(|other| other.scope.allows(&scope)) {
        return Ok(0.into());
    }
    shelf.last += 1;
    let id = shelf.last;
    let mut undo = Vec::new();
    if matches!(scope, Scope::All) {
        let database = shelf.databases.entry(name.clone()).or_default();
        if database.schema.is_empty() {
            undo.push(Undo::Create);
        }
    }
    let transaction = Transaction { name, scope, undo };
    shelf.running.insert(id, transaction);
    drop(shelf);
    visitor(context).transactions.borrow_mut().push(id);
    Ok(id.into())
}

type Work = fn(&[JsValue], &mut Context) -> JsResult<JsValue>;

/// Adds a lazy loader for `web/database.js` and its Rust backing functions.
/// Most pages and workers never touch IndexedDB, so neither the native functions
/// nor the 43 KB JS wrapper are built until first access.
pub fn add_to(tools: &JsObject, context: &mut Context) -> JsResult<()> {
    let loader = NativeFunction::from_copy_closure(|_, _, context| build_database_tools(context));
    let loader = FunctionObjectBuilder::new(context.realm(), loader)
        .name(js_string!("database"))
        .build();
    tools.set(js_string!("database"), loader, true, context)?;
    Ok(())
}

const DATABASE_SCRIPT: &str = concat!(
    "(function(shelf, site, add, extend, later, pack, unpack, parents, dispatch, dispatchAlone, state) { \"use strict\";\n",
    include_str!("web/database.js"),
    "\n})",
);

fn build_database_tools(context: &mut Context) -> JsResult<JsValue> {
    const ALL: [(&str, Work); 18] = [
        ("databases", |arguments, context| {
            let site = text(arguments, 0, context)?;
            let shelf = shelf();
            let own = shelf.databases.iter();
            let own =
                own.filter(|(name, database)| name.site == site && !database.schema.is_empty());
            let all: Vec<_> = own
                .flat_map(|(name, database)| [name.name.as_str(), database.schema.as_str()])
                .map(|text| JsString::from(text).into())
                .collect();
            drop(shelf);
            Ok(JsArray::from_iter(all, context).into())
        }),
        ("schema", |arguments, context| {
            let name = name(arguments, context)?;
            let shelf = shelf();
            let schema = shelf.databases.get(&name).map(|one| one.schema.as_str());
            Ok(JsString::from(schema.unwrap_or_default()).into())
        }),
        ("connect", |arguments, context| {
            let name = name(arguments, context)?;
            let mut shelf = shelf();
            shelf.databases.entry(name.clone()).or_default().connections += 1;
            drop(shelf);
            visitor(context).connections.borrow_mut().push(name);
            Ok(JsValue::undefined())
        }),
        ("disconnect", |arguments, context| {
            let name = name(arguments, context)?;
            let visitor = visitor(context);
            let mut connections = visitor.connections.borrow_mut();
            if let Some(at) = connections.iter().position(|other| *other == name) {
                connections.swap_remove(at);
                shelf().disconnect(&name);
            }
            Ok(JsValue::undefined())
        }),
        ("connections", |arguments, context| {
            let name = name(arguments, context)?;
            let shelf = shelf();
            let count = shelf.databases.get(&name).map_or(0, |one| one.connections);
            Ok((count as f64).into())
        }),
        ("forget", |arguments, context| {
            let name = name(arguments, context)?;
            let mut shelf = shelf();
            shelf.databases.remove(&name);
            shelf.measure(&name.site);
            Ok(JsValue::undefined())
        }),
        ("begin", begin),
        ("finish", |arguments, context| {
            let transaction = number(arguments, 0, context)?;
            let keep = arguments.get_or_undefined(1).to_boolean();
            let visitor = visitor(context);
            let mut own = visitor.transactions.borrow_mut();
            own.retain(|other| *other != transaction);
            shelf().finish(transaction, keep);
            Ok(JsValue::undefined())
        }),
        ("setSchema", |arguments, context| {
            let schema = text(arguments, 1, context)?;
            let transaction = number(arguments, 0, context)?;
            let mut shelf = shelf();
            let (transaction, database) = shelf.database(transaction)?;
            let old = std::mem::replace(&mut database.schema, schema);
            transaction.undo.push(Undo::Schema(old));
            Ok(JsValue::undefined())
        }),
        // Adds an empty store, or removes one.
        ("table", |arguments, context| {
            let (transaction, id) = (
                number(arguments, 0, context)?,
                number(arguments, 1, context)?,
            );
            let fresh = arguments.get_or_undefined(2).to_boolean();
            let mut shelf = shelf();
            let (transaction, database) = shelf.database(transaction)?;
            let old = if fresh {
                let (records, next) = (BTreeMap::new(), 1.0);
                database.tables.insert(id, Table { records, next })
            } else {
                database.tables.remove(&id)
            };
            transaction.undo.push(Undo::Table(id, old));
            Ok(JsValue::undefined())
        }),
        // Adds an empty index, or removes one.
        ("index", |arguments, context| {
            let (transaction, id) = (
                number(arguments, 0, context)?,
                number(arguments, 1, context)?,
            );
            let fresh = arguments.get_or_undefined(2).to_boolean();
            let mut shelf = shelf();
            let (transaction, database) = shelf.database(transaction)?;
            let old = if fresh {
                database.indexes.insert(id, BTreeMap::new())
            } else {
                database.indexes.remove(&id)
            };
            transaction.undo.push(Undo::Index(id, old));
            Ok(JsValue::undefined())
        }),
        // Mentions a record that exists in a new index. Returns whether that was possible.
        ("mention", |arguments, context| {
            let (transaction, table) = (
                number(arguments, 0, context)?,
                number(arguments, 1, context)?,
            );
            let index = number(arguments, 2, context)?;
            let mut entry = key(arguments.get_or_undefined(3), context)?;
            let primary = key(arguments.get_or_undefined(4), context)?;
            let unique = arguments.get_or_undefined(5).to_boolean();
            let mut shelf = shelf();
            let (transaction, database) = shelf.database(transaction)?;
            if unique && database.taken(index, &entry, &primary) {
                return Ok(false.into());
            }
            entry.extend(&primary);
            let record = database.tables.get_mut(&table);
            if let Some(record) = record.and_then(|table| table.records.get_mut(&primary)) {
                record.entries.push((index, entry.clone()));
            }
            if let Some(index) = database.indexes.get_mut(&index) {
                index.insert(entry.clone(), primary);
            }
            transaction.undo.push(Undo::Entry(index, entry));
            Ok(true.into())
        }),
        ("put", put),
        ("next", |arguments, context| {
            let (transaction, table) = (
                number(arguments, 0, context)?,
                number(arguments, 1, context)?,
            );
            let new = arguments.get_or_undefined(2).as_number();
            let mut shelf = shelf();
            let (transaction, database) = shelf.database(transaction)?;
            let found = database.tables.get_mut(&table);
            let found = found.ok_or_else(|| wrong("no such store"))?;
            let old = found.next;
            if let Some(new) = new {
                found.next = new;
                transaction.undo.push(Undo::Next(table, old));
            }
            Ok(old.into())
        }),
        ("collect", collect),
        ("count", |arguments, context| {
            let Some((table, index, range)) = part(arguments, context)? else {
                return Ok(0.into());
            };
            let transaction = number(arguments, 0, context)?;
            let mut shelf = shelf();
            let (_, database) = shelf.database(transaction)?;
            let count = if index == 0 {
                let table = database.tables.get(&table);
                table.map_or(0, |table| table.records.range(range).count())
            } else {
                let index = database.indexes.get(&index);
                index.map_or(0, |index| index.range(range).count())
            };
            Ok((count as f64).into())
        }),
        ("remove", |arguments, context| {
            let Some((table, _, range)) = part(arguments, context)? else {
                return Ok(JsValue::undefined());
            };
            let transaction = number(arguments, 0, context)?;
            let mut shelf = shelf();
            let (Transaction { name, .. }, database) = shelf.database(transaction)?;
            let site = name.site.clone();
            let Some(Table { records, .. }) = database.tables.get(&table) else {
                return Err(wrong("no such store"));
            };
            let keys = records.range(range).map(|(key, _)| key.clone());
            let keys: Vec<Key> = keys.collect();
            let mut freed = 0;
            let mut undo = Vec::new();
            for key in keys {
                let old = database.swap(table, &key, None);
                freed += old.as_ref().map_or(0, |old| old.size(&key));
                undo.push(Undo::Record(table, key, old));
            }
            shelf.database(transaction)?.0.undo.extend(undo);
            if let Some(size) = shelf.sizes.get_mut(&site) {
                *size = size.saturating_sub(freed);
            }
            Ok(JsValue::undefined())
        }),
        ("used", |arguments, context| {
            let site = text(arguments, 0, context)?;
            let used = shelf().sizes.get(&site).copied().unwrap_or_default();
            Ok(JsArray::from_iter([used as f64, MOST as f64].map(JsValue::from), context).into())
        }),
    ];
    let shelf = JsObject::with_null_proto();
    for (name, work) in ALL {
        let function = NativeFunction::from_copy_closure(move |_, arguments, context| {
            work(arguments, context)
        });
        let function = FunctionObjectBuilder::new(context.realm(), function).build();
        shelf.set(JsString::from(name), function, true, context)?;
    }
    let script = context.eval(Source::from_bytes(DATABASE_SCRIPT))?;
    shelf.set(js_string!("script"), script, true, context)?;
    Ok(shelf.into())
}
