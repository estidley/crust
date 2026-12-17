
    // --- IndexedDB -------------------------------------------------------------
    // `database.rs` keeps the records. Here are the rules around them.
    if (site && missing("indexedDB")) {
        const shelf = tools.database;
        const END = "￿";
        const ALL = 0xffffffff;
        const wrong = (name, text) => new DOMException(text, name);

        // Keys become text that sorts like they do: a letter for the kind, then the
        // key. No key is the start of another one.
        const bits = new DataView(new ArrayBuffer(8));
        const fromNumber = (value) => {
            bits.setFloat64(0, value + 0);
            const flip = bits.getUint16(0) & 0x8000 ? 0xffff : 0;
            const units = [0, 2, 4, 6].map((at) => bits.getUint16(at) ^ flip);
            if (!flip) units[0] |= 0x8000;
            return String.fromCharCode(...units);
        };
        const toNumber = (text) => {
            const flip = text.charCodeAt(0) & 0x8000 ? 0 : 0xffff;
            for (let at = 0; at < 4; at++) bits.setUint16(at * 2, text.charCodeAt(at) ^ flip);
            if (!flip) bits.setUint16(0, text.charCodeAt(0) & 0x7fff);
            return bits.getFloat64(0);
        };
        /** Returns nothing if the value can't be a key. */
        const encodeKey = (value, inside = []) => {
            if (typeof value === "number") return Number.isNaN(value) ? undefined : `\x10${fromNumber(value)}`;
            if (typeof value === "string") return `\x30${value.replace(/[\0\x01]/g, (unit) => (unit === "\0" ? "\x01\x01" : "\x01\x02"))}\0`;
            if (value instanceof Date) return Number.isNaN(value.getTime()) ? undefined : `\x20${fromNumber(value.getTime())}`;
            if (value instanceof ArrayBuffer || ArrayBuffer.isView(value)) {
                const bytes = value instanceof ArrayBuffer ? new Uint8Array(value) : new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
                return `\x40${Array.from(bytes, (byte) => String.fromCharCode(byte + 1)).join("")}\0`;
            }
            if (!Array.isArray(value) || inside.includes(value)) return undefined;
            let text = "\x50";
            for (let at = 0; at < value.length; at++) {
                const part = Object.hasOwn(value, at) ? encodeKey(value[at], [...inside, value]) : undefined;
                if (part === undefined) return undefined;
                text += part;
            }
            return `${text}\0`;
        };
        const readKey = (text, at) => {
            const kind = text[at++];
            if (kind === "\x10" || kind === "\x20") {
                const value = toNumber(text.slice(at, at + 4));
                return [kind === "\x10" ? value : new Date(value), at + 4];
            }
            if (kind === "\x50") {
                const list = [];
                while (text[at] !== "\0") {
                    const [value, next] = readKey(text, at);
                    list.push(value);
                    at = next;
                }
                return [list, at + 1];
            }
            const end = text.indexOf("\0", at);
            const inner = text.slice(at, end);
            if (kind === "\x30") return [inner.replace(/\x01([\x01\x02])/g, (_, unit) => (unit === "\x01" ? "\0" : "\x01")), end + 1];
            return [Uint8Array.from(inner, (unit) => unit.charCodeAt(0) - 1).buffer, end + 1];
        };
        const decodeKey = (text) => readKey(text, 0)[0];
        const toKey = (value) => {
            const key = encodeKey(value);
            if (key === undefined) throw wrong("DataError", "This value can't be a key");
            return key;
        };

        // Where a record has its key, such as "person.name".
        const word = "[\\p{ID_Start}$_][\\p{ID_Continue}$\\u200c\\u200d]*";
        const words = new RegExp(`^(?:${word}(?:\\.${word})*)?$`, "u");
        const checkPath = (value) => {
            const one = (value) => {
                value = String(value);
                if (!words.test(value)) throw wrong("SyntaxError", `${value} is not a key path`);
                return value;
            };
            if (!Array.isArray(value)) return one(value);
            if (!value.length) throw wrong("SyntaxError", "The key path is empty");
            return value.map(one);
        };
        const follow = (value, path) => {
            if (Array.isArray(path)) {
                const all = path.map((one) => follow(value, one));
                return all.includes(undefined) ? undefined : all;
            }
            for (const step of path === "" ? [] : path.split(".")) {
                if (typeof value === "string") value = step === "length" ? value.length : undefined;
                else if (value instanceof Blob && ["size", "type"].includes(step)) value = value[step];
                else if (value !== null && typeof value === "object" && Object.hasOwn(value, step)) value = value[step];
                else return undefined;
                if (value === undefined) return undefined;
            }
            return value;
        };
        /** Puts a key into a record, or only checks whether it would fit. */
        const inject = (value, path, key) => {
            const steps = path.split(".");
            const last = steps.pop();
            for (const step of steps) {
                if (value === null || typeof value !== "object") return false;
                if (!Object.hasOwn(value, step)) {
                    if (key === undefined) return true;
                    value[step] = {};
                }
                value = value[step];
            }
            if (value === null || typeof value !== "object") return false;
            if (key !== undefined) value[last] = key;
            return true;
        };
        const names = (list) => {
            const sorted = [...list].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
            Object.defineProperties(sorted, {
                contains: { value: (name) => sorted.includes(String(name)) },
                item: { value: (at) => sorted[at] ?? null },
            });
            return sorted;
        };
        const copyPath = (path) => (Array.isArray(path) ? [...path] : path);

        // What scripts may not see of these objects.
        const inside = new WeakMap();
        const own = (object) => {
            const found = inside.get(object);
            if (!found) throw new TypeError("Illegal invocation");
            return found;
        };
        const make = (type, details, parent) => {
            const base = type.prototype instanceof EventTarget ? EventTarget : Object;
            const object = Reflect.construct(base, [], type);
            inside.set(object, details);
            if (parent) parents.set(object, parent);
            return object;
        };
        const Closed = class { constructor() { throw new TypeError("Illegal constructor"); } };
        /** Makes a kind of object that gets events. */
        const listens = (type, ...kinds) => {
            if (!(type.prototype instanceof EventTarget)) Object.setPrototypeOf(type.prototype, EventTarget.prototype);
            for (const kind of kinds) type.prototype[`on${kind}`] = null;
        };

        class IDBVersionChangeEvent extends Event {
            constructor(type, init = {}) {
                super(type, init);
                this.oldVersion = init.oldVersion ?? 0;
                this.newVersion = init.newVersion ?? null;
            }
        }

        class IDBKeyRange extends Closed {
            get lower() { return own(this).lower; }
            get upper() { return own(this).upper; }
            get lowerOpen() { return own(this).lowerOpen; }
            get upperOpen() { return own(this).upperOpen; }
            includes(value) {
                const key = toKey(value);
                const [from, to] = own(this).bounds;
                return key >= from && key < to;
            }
            static only(value) { return range(value, value, false, false); }
            static lowerBound(value, open = false) { return range(value, undefined, open, true); }
            static upperBound(value, open = false) { return range(undefined, value, true, open); }
            static bound(lower, upper, lowerOpen = false, upperOpen = false) {
                const [from, to] = [toKey(lower), toKey(upper)];
                if (from > to || (from === to && (lowerOpen || upperOpen))) throw wrong("DataError", "This range is empty");
                return range(lower, upper, lowerOpen, upperOpen);
            }
        }
        const range = (lower, upper, lowerOpen, upperOpen) => {
            const from = lower === undefined ? "" : toKey(lower) + (lowerOpen ? END : "");
            const to = upper === undefined ? END : toKey(upper) + (upperOpen ? "" : END);
            return make(IDBKeyRange, { lower, upper, lowerOpen: Boolean(lowerOpen), upperOpen: Boolean(upperOpen), bounds: [from, to] });
        };
        const boundsOf = (query, needed) => {
            if (query instanceof IDBKeyRange) return own(query).bounds;
            if (query === undefined || query === null) {
                if (needed) throw wrong("DataError", "A key or a range is needed");
                return ["", END];
            }
            const key = toKey(query);
            return [key, key + END];
        };

        // Requests and their answers.
        class IDBRequest extends Closed {
            get result() { return answered(this).result; }
            get error() { return answered(this).error; }
            get source() { return own(this).source; }
            get transaction() { return own(this).transaction; }
            get readyState() { return own(this).done ? "done" : "pending"; }
        }
        listens(IDBRequest, "success", "error");
        class IDBOpenDBRequest extends IDBRequest {}
        listens(IDBOpenDBRequest, "blocked", "upgradeneeded");
        const answered = (asked) => {
            const details = own(asked);
            if (!details.done) throw wrong("InvalidStateError", "The request isn't done yet");
            return details;
        };
        const request = (type, source, transaction) => make(type, { done: false, result: undefined, error: null, source, transaction }, transaction);
        /** Tells a request's listeners how it went. */
        const settle = (asked, error, result, event) => {
            Object.assign(own(asked), { done: true, error: error ?? null, result });
            const told = event ?? (error ? new Event("error", { bubbles: true, cancelable: true }) : new Event("success"));
            const kept = dispatch(asked, told);
            return { kept, threw: state.get(told).threw };
        };

        // Transactions. Each one works through its requests in order, and is complete
        // when nothing is left.
        const live = [];
        class IDBTransaction extends Closed {
            get db() { return own(this).db; }
            get mode() { return own(this).mode; }
            get durability() { return own(this).durability; }
            get error() { return own(this).error; }
            get objectStoreNames() {
                const { db, mode, scope } = own(this);
                return names(mode === "versionchange" ? Object.keys(own(db).schema.stores) : scope);
            }
            objectStore(name) {
                const { db, mode, scope, stores } = own(this);
                notOver(this);
                name = String(name);
                const info = own(db).schema.stores[name];
                if (!info || (mode !== "versionchange" && !scope.includes(name))) throw wrong("NotFoundError", `This transaction has no store ${name}`);
                if (!stores.has(info.id)) stores.set(info.id, make(IDBObjectStore, { transaction: this, info, name, indexes: new Map() }));
                return stores.get(info.id);
            }
            abort() {
                notOver(this);
                abort(this, null);
            }
            commit() {
                usable(this);
                own(this).sealed = true;
            }
        }
        listens(IDBTransaction, "abort", "complete", "error");
        const notOver = (transaction) => {
            if (own(transaction).state === "done") throw wrong("InvalidStateError", "The transaction is over");
        };
        const usable = (transaction) => {
            const { state, sealed } = own(transaction);
            if (state === "done" || sealed) throw wrong("TransactionInactiveError", "The transaction is over");
        };
        const overlaps = (one, other) =>
            own(one.db).name === own(other.db).name && (one.mode !== "readonly" || other.mode !== "readonly") && one.scope.some((name) => other.scope.includes(name));
        const modes = { readonly: 0, readwrite: 1, versionchange: 2 };
        const begin = (db, scope, mode, durability = "default") => {
            const transaction = make(IDBTransaction, { db, scope, mode, durability, error: null, id: 0, queue: [], state: "waiting", sealed: false, stores: new Map(), idle: false }, db);
            live.push(transaction);
            return transaction;
        };
        /** Starts the transactions that don't have to wait for another one. */
        const startAll = () => {
            for (const [at, transaction] of [...live].entries()) {
                const details = own(transaction);
                if (details.state !== "waiting" || live.slice(0, at).some((other) => overlaps(own(other), details))) continue;
                details.id = shelf.begin(site, own(details.db).name, details.scope, modes[details.mode]);
                if (details.id) {
                    details.state = "running";
                    step(transaction);
                } else setTimeout(startAll, 4); // Another page or worker is busy with it.
            }
        };
        let steps = 0;
        const step = (transaction) => {
            const details = own(transaction);
            if (details.state !== "running") return;
            const job = details.queue.shift();
            if (!job) {
                // Scripts that wait for a promise may still ask for more.
                details.idle = true;
                return later(() => {
                    if (!details.idle) return;
                    details.idle = false;
                    if (details.queue.length) step(transaction);
                    else if (details.state === "running") finish(transaction);
                });
            }
            let result, error;
            try {
                result = job.work(details.id);
            } catch (problem) {
                error = problem;
            }
            const { kept, threw } = settle(job.asked, error, result);
            if (details.state !== "running") return;
            if (threw) return abort(transaction, wrong("AbortError", "A listener threw an error"));
            if (error && kept) return abort(transaction, error);
            // Promises go first. Now and then, so does everything else.
            if (++steps % 64) Promise.resolve().then(() => step(transaction));
            else later(() => step(transaction));
        };
        const ask = (source, transaction, work, again) => {
            usable(transaction);
            const asked = again ?? request(IDBRequest, source, transaction);
            own(transaction).queue.push({ asked, work });
            return asked;
        };
        const end = (transaction, keep) => {
            const details = own(transaction);
            details.state = "done";
            if (details.id) shelf.finish(details.id, keep);
            live.splice(live.indexOf(transaction), 1);
            later(startAll);
        };
        const finish = (transaction) => {
            end(transaction, true);
            dispatch(transaction, new Event("complete"));
            own(transaction).after?.(true);
            leave(own(transaction).db);
        };
        const abort = (transaction, error) => {
            const details = own(transaction);
            const { queue } = details;
            details.error = error;
            details.queue = [];
            end(transaction, false);
            if (details.mode === "versionchange") Object.assign(own(details.db), { schema: JSON.parse(details.before), closing: true });
            later(() => {
                for (const { asked } of queue) settle(asked, wrong("AbortError", "The transaction was stopped"));
                dispatch(transaction, new Event("abort", { bubbles: true }));
                details.after?.(false);
                leave(details.db);
            });
        };

        // Databases.
        const opened = new Set();
        class IDBDatabase extends Closed {
            get name() { return own(this).name; }
            get version() { return own(this).schema.version; }
            get objectStoreNames() { return names(Object.keys(own(this).schema.stores)); }
            close() {
                own(this).closing = true;
                leave(this);
            }
            transaction(stores, mode = "readonly", options = {}) {
                const { schema, closing } = own(this);
                if (upgradeOf(this)) throw wrong("InvalidStateError", "The database is being upgraded");
                if (closing) throw wrong("InvalidStateError", "The database is closed");
                const several = typeof stores !== "string" && stores?.[Symbol.iterator];
                const scope = [...new Set(several ? Array.from(stores, String) : [String(stores)])];
                for (const name of scope) if (!Object.hasOwn(schema.stores, name)) throw wrong("NotFoundError", `There is no store ${name}`);
                if (!scope.length) throw wrong("InvalidAccessError", "A transaction needs a store");
                if (mode !== "readonly" && mode !== "readwrite") throw new TypeError(`${mode} is not a transaction mode`);
                const transaction = begin(this, scope, mode, options?.durability);
                later(startAll);
                return transaction;
            }
            createObjectStore(name, options) {
                const transaction = upgrading(this);
                const { schema } = own(this);
                name = String(name);
                const keyPath = options?.keyPath === undefined || options.keyPath === null ? null : checkPath(options.keyPath);
                const auto = Boolean(options?.autoIncrement);
                if (Object.hasOwn(schema.stores, name)) throw wrong("ConstraintError", `There already is a store ${name}`);
                if (auto && (keyPath === "" || Array.isArray(keyPath))) throw wrong("InvalidAccessError", "Numbered records need a plain key path");
                const id = schema.next++;
                schema.stores[name] = { id, keyPath, auto, indexes: {} };
                shelf.table(own(transaction).id, id, true);
                keepSchema(transaction);
                return transaction.objectStore(name);
            }
            deleteObjectStore(name) {
                const transaction = upgrading(this);
                const { schema } = own(this);
                name = String(name);
                if (!Object.hasOwn(schema.stores, name)) throw wrong("NotFoundError", `There is no store ${name}`);
                const info = schema.stores[name];
                for (const index of Object.values(info.indexes)) shelf.index(own(transaction).id, index.id, false);
                shelf.table(own(transaction).id, info.id, false);
                gone.add(info);
                delete schema.stores[name];
                keepSchema(transaction);
            }
        }
        listens(IDBDatabase, "abort", "close", "error", "versionchange");
        const upgradeOf = (db) => live.find((other) => own(other).db === db && own(other).mode === "versionchange");
        const upgrading = (db) => {
            const transaction = upgradeOf(db);
            if (!transaction) throw wrong("InvalidStateError", "This only works while a database is upgraded");
            usable(transaction);
            return transaction;
        };
        const keepSchema = (transaction) => shelf.setSchema(own(transaction).id, JSON.stringify(own(own(transaction).db).schema));
        /** Gives up a closed database once its transactions are over. */
        const leave = (db) => {
            const { closing, name } = own(db);
            if (!closing || !opened.has(db) || live.some((other) => own(other).db === db)) return;
            opened.delete(db);
            shelf.disconnect(site, name);
        };

        // Stores and indexes. These were deleted, but scripts may still hold them.
        const gone = new WeakSet();
        const alive = (source) => {
            const { info, store } = own(source);
            if (gone.has(info) || (store && gone.has(own(store).info))) throw wrong("InvalidStateError", "This was deleted");
            return own(store ?? source).transaction;
        };
        const writable = (store) => {
            const transaction = alive(store);
            usable(transaction);
            if (own(transaction).mode === "readonly") throw wrong("ReadOnlyError", "This transaction only reads");
            return transaction;
        };
        const indexKeys = (index, value) => {
            const found = follow(value, index.keyPath);
            if (found === undefined) return [];
            const all = index.multi && Array.isArray(found) ? found.map((one) => encodeKey(one)) : [encodeKey(found)];
            return new Set(all.filter((key) => key !== undefined));
        };
        const entriesFor = (info, value) => {
            const entries = [];
            for (const index of Object.values(info.indexes)) {
                for (const key of indexKeys(index, value)) entries.push(index.id, index.unique, key);
            }
            return entries;
        };
        const write = (store, value, key, fresh, cursor) => {
            const transaction = writable(store);
            const { info } = own(store);
            const { keyPath, auto } = info;
            if (!cursor && keyPath !== null && key !== undefined) throw wrong("DataError", "Records of this store have their own key");
            if (keyPath === null && !auto && key === undefined) throw wrong("DataError", "The record needs a key");
            let encoded = key === undefined ? undefined : toKey(key);
            let text = pack(value);
            const looksInside = keyPath !== null || Object.keys(info.indexes).length > 0;
            const copy = looksInside ? unpack(text) : undefined;
            if (keyPath !== null) {
                const found = follow(copy, keyPath);
                if (found !== undefined) {
                    const inner = toKey(found);
                    if (cursor && inner !== encoded) throw wrong("DataError", "The key can't change");
                    encoded = inner;
                } else if (cursor || !auto || !inject(copy, keyPath)) throw wrong("DataError", "The record has no key");
            }
            return ask(cursor ?? store, transaction, (id) => {
                if (auto && encoded === undefined) {
                    const next = shelf.next(id, info.id);
                    if (next > 2 ** 53) throw wrong("ConstraintError", "There are no numbers left");
                    encoded = toKey(next);
                    shelf.next(id, info.id, next + 1);
                    if (keyPath !== null) {
                        inject(copy, keyPath, next);
                        text = pack(copy);
                    }
                } else if (auto && encoded[0] === "\x10") {
                    const given = Math.min(Math.floor(decodeKey(encoded)), 2 ** 53);
                    if (given >= shelf.next(id, info.id)) shelf.next(id, info.id, given === 2 ** 53 ? given + 2 : given + 1);
                }
                const problem = shelf.put(id, info.id, encoded, text, fresh, looksInside ? entriesFor(info, copy) : []);
                if (problem === 1) throw wrong("ConstraintError", "There already is a record with this key");
                if (problem === 2) throw wrong("ConstraintError", "A unique index already has this key");
                if (problem === 3) throw wrong("QuotaExceededError", "This site has stored too much");
                return decodeKey(encoded);
            });
        };
        const placeOf = (source) => {
            const { store, info } = own(source);
            return store ? [own(store).info.id, info.id] : [info.id, 0];
        };
        const first = (source, query, value) => {
            const transaction = alive(source);
            usable(transaction);
            const bounds = boundsOf(query, true);
            return ask(source, transaction, (id) => {
                const [position, key, text] = shelf.collect(id, ...placeOf(source), ...bounds, 1, false, value);
                if (position === undefined) return undefined;
                return value ? unpack(text) : decodeKey(key);
            });
        };
        const several = (source, query, count, values) => {
            const transaction = alive(source);
            usable(transaction);
            const bounds = boundsOf(query, false);
            const most = count === undefined ? ALL : Math.trunc(Number(count)) || ALL;
            if (!(most > 0 && most <= ALL)) throw new TypeError(`${count} is not a number of records`);
            return ask(source, transaction, (id) => {
                const found = shelf.collect(id, ...placeOf(source), ...bounds, most, false, values);
                const list = [];
                for (let at = 0; at < found.length; at += 3) list.push(values ? unpack(found[at + 2]) : decodeKey(found[at + 1]));
                return list;
            });
        };
        const needed = (given) => {
            if (!given.length) throw new TypeError("A key or a range is needed");
            return given[0];
        };
        /** What stores and indexes have in common. */
        const reading = {
            get(...query) { return first(this, needed(query), true); },
            getKey(...query) { return first(this, needed(query), false); },
            getAll(query, count) { return several(this, query, count, true); },
            getAllKeys(query, count) { return several(this, query, count, false); },
            count(query) {
                const transaction = alive(this);
                usable(transaction);
                const bounds = boundsOf(query, false);
                return ask(this, transaction, (id) => shelf.count(id, ...placeOf(this), ...bounds));
            },
            openCursor(query, direction = "next") { return cursor(this, query, direction, IDBCursorWithValue); },
            openKeyCursor(query, direction = "next") { return cursor(this, query, direction, IDBCursor); },
        };
        /** Gives a store or an index another name, during an upgrade. */
        const rename = (object, list, transaction, name) => {
            upgrading(own(transaction).db);
            alive(object);
            const details = own(object);
            name = String(name);
            if (name === details.name) return;
            if (Object.hasOwn(list, name)) throw wrong("ConstraintError", `${name} already exists`);
            delete list[details.name];
            list[name] = details.info;
            details.name = name;
            keepSchema(transaction);
        };
        class IDBObjectStore extends Closed {
            get name() { return own(this).name; }
            set name(name) {
                const { transaction } = own(this);
                rename(this, own(own(transaction).db).schema.stores, transaction, name);
            }
            get keyPath() { return copyPath(own(this).info.keyPath); }
            get autoIncrement() { return own(this).info.auto; }
            get transaction() { return own(this).transaction; }
            get indexNames() { return names(Object.keys(own(this).info.indexes)); }
            put(value, key) { return write(this, value, key, false); }
            add(value, key) { return write(this, value, key, true); }
            delete(...query) {
                const transaction = writable(this);
                const bounds = boundsOf(needed(query), true);
                return ask(this, transaction, (id) => shelf.remove(id, ...placeOf(this), ...bounds));
            }
            clear() {
                const transaction = writable(this);
                return ask(this, transaction, (id) => shelf.remove(id, ...placeOf(this), "", END));
            }
            index(name) {
                const { info, indexes } = own(this);
                notOver(alive(this));
                name = String(name);
                if (!Object.hasOwn(info.indexes, name)) throw wrong("NotFoundError", `There is no index ${name}`);
                const index = info.indexes[name];
                if (!indexes.has(index.id)) indexes.set(index.id, make(IDBIndex, { store: this, info: index, name }));
                return indexes.get(index.id);
            }
            createIndex(name, keyPath, options) {
                const { transaction, info } = own(this);
                const { db, id } = own(upgrading(own(transaction).db));
                alive(this);
                name = String(name);
                if (Object.hasOwn(info.indexes, name)) throw wrong("ConstraintError", `There already is an index ${name}`);
                keyPath = checkPath(keyPath);
                const multi = Boolean(options?.multiEntry);
                if (multi && Array.isArray(keyPath)) throw wrong("InvalidAccessError", "An index can't have several key paths and several entries");
                const index = { id: own(db).schema.next++, keyPath, unique: Boolean(options?.unique), multi };
                shelf.index(id, index.id, true);
                info.indexes[name] = index;
                keepSchema(transaction);
                // Requests from before this one still have to run, so this waits for them.
                own(transaction).queue.push({ asked: request(IDBRequest, this, null), work: () => {
                    if (gone.has(index) || gone.has(info)) return;
                    const found = shelf.collect(id, info.id, 0, "", END, ALL, false, true);
                    for (let at = 0; at < found.length; at += 3) {
                        for (const key of indexKeys(index, unpack(found[at + 2]))) {
                            if (!shelf.mention(id, info.id, index.id, key, found[at + 1], index.unique)) throw wrong("ConstraintError", "Two records have the same key");
                        }
                    }
                } });
                return this.index(name);
            }
            deleteIndex(name) {
                const { transaction, info } = own(this);
                const { id } = own(upgrading(own(transaction).db));
                alive(this);
                name = String(name);
                if (!Object.hasOwn(info.indexes, name)) throw wrong("NotFoundError", `There is no index ${name}`);
                shelf.index(id, info.indexes[name].id, false);
                gone.add(info.indexes[name]);
                delete info.indexes[name];
                keepSchema(transaction);
            }
        }
        class IDBIndex extends Closed {
            get name() { return own(this).name; }
            set name(name) {
                const { store } = own(this);
                rename(this, own(store).info.indexes, own(store).transaction, name);
            }
            get objectStore() { return own(this).store; }
            get keyPath() { return copyPath(own(this).info.keyPath); }
            get multiEntry() { return own(this).info.multi; }
            get unique() { return own(this).info.unique; }
        }
        for (const type of [IDBObjectStore, IDBIndex]) extend(type.prototype, reading);

        // Cursors walk through a store or an index.
        const cursor = (source, query, direction, type) => {
            const transaction = alive(source);
            usable(transaction);
            if (!["next", "nextunique", "prev", "prevunique"].includes(direction)) throw new TypeError(`${direction} is not a direction`);
            const [from, to] = boundsOf(query, false);
            const made = make(type, { source, direction, from, to, ready: false, values: type === IDBCursorWithValue });
            own(made).request = ask(source, transaction, (id) => move(made, id, 1));
            return own(made).request;
        };
        const move = (cursor, id, times) => {
            const details = own(cursor);
            const back = details.direction.startsWith("prev");
            const unique = details.direction.endsWith("unique");
            const place = placeOf(details.source);
            const find = (from, to, back) => shelf.collect(id, ...place, from, to, 1, back, details.values);
            for (; times > 0; times--) {
                let [position, primary, value] = find(details.from, details.to, back);
                if (position === undefined) {
                    details.key = details.primaryKey = details.value = undefined;
                    return null;
                }
                const indexed = place[1] !== 0;
                const key = indexed ? position.slice(0, position.length - primary.length) : position;
                if (back && unique && indexed) [position, primary, value] = find(key, key + END, false);
                if (back) details.to = unique ? key : position;
                else details.from = (unique ? key : position) + END;
                Object.assign(details, { position, indexKey: key, primary });
                if (times > 1) continue;
                details.key = decodeKey(key);
                details.primaryKey = decodeKey(primary);
                details.value = details.values ? unpack(value) : undefined;
            }
            details.ready = true;
            return cursor;
        };
        /** Checks whether a cursor can go on, and asks for the next record. */
        const goOn = (cursor, times, wanted) => {
            const details = own(cursor);
            const transaction = alive(details.source);
            usable(transaction);
            if (!details.ready) throw wrong("InvalidStateError", "The cursor is moving, or has reached the end");
            const place = wanted?.(details);
            if (place) {
                const back = details.direction.startsWith("prev");
                if (back ? place.to >= place.now : place.to <= place.now) throw wrong("DataError", "The cursor is already past this key");
                if (back) details.to = place.to + END < details.to ? place.to + END : details.to;
                else details.from = place.to > details.from ? place.to : details.from;
            }
            details.ready = false;
            Object.assign(own(details.request), { done: false, result: undefined });
            ask(details.source, transaction, (id) => move(cursor, id, times), details.request);
        };
        /** The store whose record a cursor is at. */
        const recordStore = (cursor) => {
            const { source, ready, values } = own(cursor);
            const store = source instanceof IDBIndex ? own(source).store : source;
            alive(source);
            writable(store);
            if (!ready || !values) throw wrong("InvalidStateError", "The cursor has no record");
            return store;
        };
        class IDBCursor extends Closed {
            get source() { return own(this).source; }
            get direction() { return own(this).direction; }
            get key() { return own(this).key; }
            get primaryKey() { return own(this).primaryKey; }
            get request() { return own(this).request; }
            advance(count) {
                count = Math.trunc(Number(count));
                if (!(count > 0 && count <= ALL)) throw new TypeError("A cursor can only move ahead");
                goOn(this, count);
            }
            continue(key) {
                goOn(this, 1, ({ indexKey }) => (key === undefined ? null : { to: toKey(key), now: indexKey }));
            }
            continuePrimaryKey(key, primaryKey) {
                goOn(this, 1, ({ source, direction, position }) => {
                    if (!(source instanceof IDBIndex) || direction.endsWith("unique")) throw wrong("InvalidAccessError", "This only works for an index, with every record");
                    return { to: toKey(key) + toKey(primaryKey), now: position };
                });
            }
            update(value) { return write(recordStore(this), value, own(this).primaryKey, false, this); }
            delete() {
                const store = recordStore(this);
                const { primary } = own(this);
                return ask(this, own(store).transaction, (id) => shelf.remove(id, ...placeOf(store), primary, primary + END));
            }
        }
        class IDBCursorWithValue extends IDBCursor {
            get value() { return own(this).value; }
        }

        // Opening and deleting. Each database does one at a time.
        const lines = new Map();
        const inLine = (name, task) => {
            const line = lines.get(name) ?? [];
            const next = () => {
                line.shift();
                if (line.length) later(line[0]);
                else lines.delete(name);
            };
            line.push(() => task(next));
            lines.set(name, line);
            if (line.length === 1) later(line[0]);
        };
        const schemaOf = (name) => {
            const text = shelf.schema(site, name);
            return text ? JSON.parse(text) : { version: 0, next: 1, stores: {} };
        };
        /** Asks everyone to close a database, and goes on when they have. */
        const whenFree = (asked, name, oldVersion, newVersion, then) => {
            const change = (type) => new IDBVersionChangeEvent(type, { oldVersion, newVersion });
            for (const db of [...opened]) if (own(db).name === name && !own(db).closing) dispatch(db, change("versionchange"));
            let told = false;
            const look = () => {
                if (!shelf.connections(site, name)) return then();
                if (!told) dispatch(asked, change("blocked"));
                told = true;
                setTimeout(look, 10);
            };
            later(look);
        };
        const connect = (name, schema) => {
            const db = make(IDBDatabase, { name, schema, closing: false });
            opened.add(db);
            shelf.connect(site, name);
            return db;
        };
        const upgrade = (asked, name, version, next, again) => {
            const schema = schemaOf(name);
            const before = JSON.stringify(schema);
            const oldVersion = schema.version;
            const db = connect(name, schema);
            const transaction = begin(db, [], "versionchange");
            const details = own(transaction);
            Object.assign(details, { before, state: "held" });
            details.after = (worked) => {
                own(asked).transaction = null;
                parents.delete(asked);
                if (worked && !own(db).closing) settle(asked, null, db);
                else settle(asked, wrong("AbortError", "The upgrade was stopped"));
                next();
            };
            const start = () => {
                details.id = shelf.begin(site, name, [], modes.versionchange);
                if (!details.id) return setTimeout(start, 4);
                if (schemaOf(name).version !== oldVersion) {
                    // Another page or worker was faster.
                    end(transaction, true);
                    db.close();
                    return again();
                }
                schema.version = version;
                keepSchema(transaction);
                details.state = "running";
                own(asked).transaction = transaction;
                parents.set(asked, transaction);
                const { threw } = settle(asked, null, db, new IDBVersionChangeEvent("upgradeneeded", { oldVersion, newVersion: version }));
                if (details.state !== "running") return;
                if (threw) return abort(transaction, wrong("AbortError", "A listener threw an error"));
                later(() => step(transaction));
            };
            start();
        };
        class IDBFactory extends Closed {
            open(name, version) {
                name = String(name);
                if (version !== undefined) {
                    version = Math.trunc(Number(version));
                    if (!(version >= 1 && version <= Number.MAX_SAFE_INTEGER)) throw new TypeError("A version has to be at least 1");
                }
                const asked = request(IDBOpenDBRequest, null, null);
                inLine(name, (next) => {
                    const look = () => {
                        const schema = schemaOf(name);
                        const wanted = version ?? (schema.version || 1);
                        if (wanted > schema.version) return whenFree(asked, name, schema.version, wanted, () => upgrade(asked, name, wanted, next, look));
                        if (wanted < schema.version) settle(asked, wrong("VersionError", `The database already has version ${schema.version}`));
                        else settle(asked, null, connect(name, schema));
                        next();
                    };
                    look();
                });
                return asked;
            }
            deleteDatabase(name) {
                name = String(name);
                const asked = request(IDBOpenDBRequest, null, null);
                inLine(name, (next) => {
                    const { version } = schemaOf(name);
                    whenFree(asked, name, version, null, () => {
                        shelf.forget(site, name);
                        settle(asked, null, undefined, new IDBVersionChangeEvent("success", { oldVersion: version }));
                        next();
                    });
                });
                return asked;
            }
            async databases() {
                const found = shelf.databases(site);
                const list = [];
                for (let at = 0; at < found.length; at += 2) list.push({ name: found[at], version: JSON.parse(found[at + 1]).version });
                return list;
            }
            cmp(one, other) {
                const [a, b] = [toKey(one), toKey(other)];
                return a < b ? -1 : a > b ? 1 : 0;
            }
        }
        const all = { IDBFactory, IDBDatabase, IDBObjectStore, IDBIndex, IDBCursor, IDBCursorWithValue, IDBKeyRange, IDBRequest, IDBOpenDBRequest, IDBTransaction, IDBVersionChangeEvent };
        for (const [name, type] of Object.entries(all)) {
            add(name, type);
            Object.defineProperty(type.prototype, Symbol.toStringTag, { value: name, configurable: true });
        }
        const factory = make(IDBFactory, {});
        Object.defineProperty(globalThis, "indexedDB", { get: () => factory, enumerable: true, configurable: true });
    }
