
    // --- WebAssembly -----------------------------------------------------------
    // `wasm.rs` does the work. Here, everything it made is known by a number.
    const wasm = {
        CompileError: class CompileError extends Error { get name() { return "CompileError"; } },
        LinkError: class LinkError extends Error { get name() { return "LinkError"; } },
        RuntimeError: class RuntimeError extends Error { get name() { return "RuntimeError"; } },
    };
    tools.runtimeError = (error) => new wasm.RuntimeError(error.message);
    const numbers = new WeakMap();
    const known = { memory: new Map(), table: new Map(), global: new Map() };
    const numberOf = (thing, type) => {
        if (!(thing instanceof type)) throw new TypeError(`not a WebAssembly.${type.name}`);
        return numbers.get(thing);
    };
    /** Makes the object for a number, or finds the one it already has. */
    const wrap = (kind, type, number) => {
        let thing = known[kind].get(number);
        if (!thing) {
            thing = Object.create(type.prototype);
            numbers.set(thing, number);
            known[kind].set(number, thing);
        }
        return thing;
    };
    const register = (kind, thing, number) => {
        numbers.set(thing, number);
        known[kind].set(number, thing);
    };
    const bytesOf = (source) => {
        if (source instanceof ArrayBuffer) return new Uint8Array(source);
        if (ArrayBuffer.isView(source)) return new Uint8Array(source.buffer, source.byteOffset, source.byteLength);
        throw new TypeError("WebAssembly needs an ArrayBuffer or a view of one");
    };
    /** Parts of a module that only tools read. */
    const customSections = (bytes) => {
        const sections = [];
        let at = 8;
        const number = () => {
            let value = 0;
            for (let shift = 0; ; shift += 7) {
                const byte = bytes[at++];
                value += (byte & 127) * 2 ** shift;
                if (byte < 128) return value;
            }
        };
        while (at < bytes.length) {
            const id = bytes[at++];
            const size = number();
            const end = at + size;
            if (id === 0) {
                const length = number();
                const name = new TextDecoder().decode(bytes.slice(at, at + length));
                sections.push({ name, data: bytes.slice(at + length, end) });
            }
            at = end;
        }
        return sections;
    };
    const modules = new WeakMap();
    const limitsOf = (limits, what) => {
        if (typeof limits !== "object" || limits === null) throw new TypeError(`${what} needs its limits`);
        const least = limits.initial ?? limits.minimum;
        if (least === undefined) throw new TypeError(`${what} needs an initial size`);
        if (limits.maximum !== undefined && limits.maximum < least) throw new RangeError("the maximum is below the initial size");
        return [least, limits.maximum];
    };
    const zero = { i64: 0n, externref: undefined, anyfunc: null, funcref: null };

    wasm.Module = class Module {
        constructor(source) {
            const bytes = bytesOf(source);
            let number;
            try {
                number = tools.compile(bytes);
            } catch (error) {
                throw new wasm.CompileError(error.message);
            }
            modules.set(this, { number, sections: customSections(bytes), ...tools.describe(number) });
        }
        static exports(module) { return modules.get(module).exports.map(({ name, kind }) => ({ name, kind })); }
        static imports(module) { return modules.get(module).imports.map(({ module, name, kind }) => ({ module, name, kind })); }
        static customSections(module, name) {
            return modules.get(module).sections.filter((one) => one.name === String(name)).map((one) => one.data.slice().buffer);
        }
    };
    wasm.Memory = class Memory {
        constructor(limits) { register("memory", this, tools.memory(...limitsOf(limits, "Memory"))); }
        get buffer() { return tools.buffer(numberOf(this, wasm.Memory)); }
        grow(pages) {
            try {
                return tools.growMemory(numberOf(this, wasm.Memory), pages);
            } catch (error) {
                throw new RangeError(error.message);
            }
        }
    };
    wasm.Table = class Table {
        constructor(limits, first = null) { register("table", this, tools.table(limits?.element, ...limitsOf(limits, "Table"), first)); }
        get length() { return tools.tableSize(numberOf(this, wasm.Table)); }
        get(index) { return tools.tableGet(numberOf(this, wasm.Table), index); }
        set(index, value = null) { tools.tableSet(numberOf(this, wasm.Table), index, value); }
        grow(count, value = null) { return tools.growTable(numberOf(this, wasm.Table), count, value); }
    };
    wasm.Global = class Global {
        constructor(type, value) {
            if (value === undefined) value = type.value in zero ? zero[type.value] : 0;
            register("global", this, tools.global(type.value, Boolean(type.mutable), value));
        }
        get value() { return tools.globalGet(numberOf(this, wasm.Global)); }
        set value(value) { tools.globalSet(numberOf(this, wasm.Global), value); }
        valueOf() { return this.value; }
    };
    const types = { memory: wasm.Memory, table: wasm.Table, global: wasm.Global };
    wasm.Instance = class Instance {
        constructor(module, imports) {
            const about = modules.get(module);
            if (!about) throw new TypeError("Instance needs a WebAssembly.Module");
            if (about.imports.length && (typeof imports !== "object" || imports === null)) throw new TypeError("this module needs imports");
            const given = about.imports.map(({ module: from, name, kind, of }) => {
                const where = imports[from];
                if (where === null || !["object", "function"].includes(typeof where)) throw new TypeError(`the import "${from}" is not an object`);
                const value = where[name];
                const wrongKind = () => new wasm.LinkError(`the import "${from}.${name}" is not a ${kind}`);
                if (kind === "function") {
                    if (typeof value !== "function") throw wrongKind();
                    return value;
                }
                if (kind === "global" && ["number", "bigint"].includes(typeof value)) return numbers.get(new wasm.Global({ value: of }, value));
                if (!(value instanceof (types[kind] ?? Object))) throw wrongKind();
                return numbers.get(value);
            });
            let made;
            try {
                made = tools.instantiate(about.number, given);
            } catch (error) {
                if (error?.constructor !== Error) throw error;
                throw /^wasm trap|out of bounds/.test(error.message) ? new wasm.RuntimeError(error.message) : new wasm.LinkError(error.message);
            }
            const exports = Object.create(null);
            about.exports.forEach(({ name, kind }, i) => { exports[name] = kind in types ? wrap(kind, types[kind], made[i]) : made[i]; });
            Object.defineProperty(this, "exports", { value: Object.freeze(exports), enumerable: true });
        }
    };
    const streamed = async (source) => {
        const response = await source;
        if (!(response instanceof Response)) throw new TypeError("WebAssembly needs a Response");
        if (!response.ok) throw new TypeError(`the server answered with ${response.status}`);
        if ((response.headers.get("content-type") ?? "").split(";")[0].trim().toLowerCase() !== "application/wasm") {
            throw new TypeError("the server has to send WebAssembly as application/wasm");
        }
        return response.arrayBuffer();
    };
    wasm.validate = (source) => tools.validate(bytesOf(source));
    wasm.compile = async (source) => new wasm.Module(source);
    wasm.compileStreaming = async (source) => new wasm.Module(await streamed(source));
    wasm.instantiate = async (source, imports) => {
        if (source instanceof wasm.Module) return new wasm.Instance(source, imports);
        const module = new wasm.Module(source);
        return { module, instance: new wasm.Instance(module, imports) };
    };
    wasm.instantiateStreaming = async (source, imports) => wasm.instantiate(await streamed(source), imports);
    const assembly = Object.defineProperty({}, Symbol.toStringTag, { value: "WebAssembly", configurable: true });
    for (const [name, value] of Object.entries(wasm)) {
        Object.defineProperty(assembly, name, { value, writable: true, configurable: true });
        if (value.prototype) Object.defineProperty(value.prototype, Symbol.toStringTag, { value: `WebAssembly.${name}`, configurable: true });
    }
    if (missing("WebAssembly")) add("WebAssembly", assembly);
