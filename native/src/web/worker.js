
    // --- Workers ---------------------------------------------------------------
    // Each one has its own thread and engine, see `worker.rs`. This code runs on
    // both sides. Messages travel as JSON, with objects in a list so that they can
    // point to each other.
    const cannotCopy = (what) => new DOMException(`${what} can't be copied`, "DataCloneError");
    const pack = (root, options) => {
        const transfer = Array.isArray(options) ? options : [...(options?.transfer ?? [])];
        const objects = [];
        const seen = new Map();
        const visit = (value) => {
            if (value === null || ["string", "boolean"].includes(typeof value)) return value;
            if (typeof value === "undefined") return {};
            if (typeof value === "number") return Number.isFinite(value) && !Object.is(value, -0) ? value : { number: Object.is(value, -0) ? "-0" : String(value) };
            if (typeof value === "bigint") return { big: String(value) };
            if (typeof value !== "object") throw cannotCopy(typeof value);
            if (!seen.has(value)) {
                seen.set(value, objects.push(null) - 1);
                objects[seen.get(value)] = describe(value);
            }
            return { at: seen.get(value) };
        };
        const describe = (value) => {
            if (Array.isArray(value)) return ["array", value.length, Object.keys(value).map((key) => [key, visit(value[key])])];
            if (value instanceof Date) return ["date", visit(value.getTime())];
            if (value instanceof RegExp) return ["regexp", value.source, value.flags];
            if (value instanceof Map) return ["map", [...value].map(([key, item]) => [visit(key), visit(item)])];
            if (value instanceof Set) return ["set", [...value].map(visit)];
            if (value instanceof ArrayBuffer) return ["buffer", toLetters(new Uint8Array(value))];
            if (ArrayBuffer.isView(value)) return ["view", value.constructor.name, visit(value.buffer), value.byteOffset, value.length ?? value.byteLength];
            if (value instanceof Error) return ["error", value.name, value.message];
            if (value instanceof Blob) return ["blob", contents.get(value), value.type];
            if (value instanceof Number || value instanceof String || value instanceof Boolean) return ["boxed", visit(value.valueOf())];
            const tag = Object.prototype.toString.call(value).slice(8, -1);
            if (tag !== "Object" || value.nodeType !== undefined) throw cannotCopy(tag);
            return ["object", Object.keys(value).map((key) => [key, visit(value[key])])];
        };
        for (const one of transfer) if (!(one instanceof ArrayBuffer)) throw cannotCopy("this kind of transfer");
        const text = JSON.stringify({ root: visit(root), objects });
        for (const one of transfer) one.transfer();
        return text;
    };
    const unpack = (text) => {
        const { root, objects } = JSON.parse(text);
        const made = [];
        const visit = (value) => {
            if (value === null || typeof value !== "object") return value;
            if ("number" in value) return Number(value.number);
            if ("big" in value) return BigInt(value.big);
            if ("at" in value) return value.at in made ? made[value.at] : make(value.at);
            return undefined;
        };
        const fill = (object, entries) => { for (const [key, value] of entries) object[key] = visit(value); };
        const make = (at) => {
            const [kind, one, two, three, four] = objects[at];
            switch (kind) {
                case "array": made[at] = new Array(one); fill(made[at], two); break;
                case "object": made[at] = {}; fill(made[at], one); break;
                case "map": made[at] = new Map(); for (const [key, value] of one) made[at].set(visit(key), visit(value)); break;
                case "set": made[at] = new Set(); for (const value of one) made[at].add(visit(value)); break;
                case "date": made[at] = new Date(visit(one)); break;
                case "regexp": made[at] = new RegExp(one, two); break;
                case "buffer": made[at] = toBytes(one).buffer; break;
                case "view": made[at] = new globalThis[one](visit(two), three, four); break;
                case "blob": made[at] = new Blob([], { type: two }); contents.set(made[at], one); break;
                case "boxed": made[at] = Object(visit(one)); break;
                case "error": {
                    const type = typeof globalThis[one] === "function" ? globalThis[one] : Error;
                    made[at] = type === DOMException ? new DOMException(two) : new type(two);
                }
            }
            return made[at];
        };
        return visit(root);
    };
    /** Adds `onmessage` and the like. */
    const handlers = (target, ...kinds) => {
        for (const kind of kinds) {
            const set = new WeakMap();
            Object.defineProperty(target, `on${kind}`, {
                configurable: true,
                get() { return set.get(this ?? globalThis)?.handler ?? null; },
                set(handler) {
                    const self = this ?? globalThis;
                    if (!set.has(self)) {
                        const entry = { handler: null };
                        set.set(self, entry);
                        self.addEventListener(kind, (event) => entry.handler?.call(self, event));
                    }
                    set.get(self).handler = typeof handler === "function" ? handler : null;
                },
            });
        }
    };
    const hand = (target, message) => {
        if (message.error === undefined) return target.dispatchEvent(new MessageEvent("message", { data: unpack(message.post) }));
        const event = new Event("error", { cancelable: true });
        Object.defineProperty(event, "message", { value: message.error });
        target.dispatchEvent(event);
    };
    if (missing("Worker")) {
        add("Worker", class Worker extends EventTarget {
            #id;
            constructor(address, { type = "classic", name = "" } = {}) {
                super();
                const url = new URL(String(address), document.baseURI);
                const own = url.protocol === "blob:";
                if (!own && url.protocol !== "data:" && url.origin !== new URL(document.baseURI).origin) {
                    throw new DOMException("A worker has to come from the same site", "SecurityError");
                }
                const blob = own ? blobs.get(url.href) : undefined;
                const code = blob && decode(contents.get(blob));
                this.#id = request("worker", { url: own ? document.baseURI : url.href, name: String(name), module: type === "module", code }, (message) => {
                    hand(this, message);
                    return true;
                });
            }
            postMessage(value, options) { tell("post", { id: this.#id, data: pack(value, options) }); }
            terminate() {
                answers.delete(this.#id);
                tell("end", { id: this.#id });
            }
        });
        handlers(Worker.prototype, "message", "messageerror", "error");
    }
    if (worker) {
        const hide = ["window", "document", "localStorage", "sessionStorage", "parent", "top", "frames", "opener", "alert", "confirm", "prompt", "history", "open", "requestIdleCallback", "getComputedStyle", "matchMedia", "customElements", "scrollTo", "Image", "innerWidth", "innerHeight"];
        for (const name of hide) if (!Reflect.deleteProperty(globalThis, name)) globalThis[name] = undefined;
        add("WorkerGlobalScope", class WorkerGlobalScope extends EventTarget {});
        add("DedicatedWorkerGlobalScope", class DedicatedWorkerGlobalScope extends WorkerGlobalScope {
            static [Symbol.hasInstance](value) { return value === globalThis; }
        });
        Object.defineProperty(WorkerGlobalScope, Symbol.hasInstance, { value: (value) => value === globalThis });
        add("name", worker.name);
        add("postMessage", (value, options) => tell("post", { id: 0, data: pack(value, options) }));
        add("close", () => tell("end", { id: 0 }));
        add("importScripts", (...addresses) => {
            for (const address of addresses.map((one) => new URL(String(one), document.baseURI).href)) {
                const blob = blobs.get(address);
                const [status, , text] = blob ? [200, "", decode(contents.get(blob))] : bridge(address);
                if (status < 200 || status > 299) throw new DOMException(`${address} can't be loaded`, "NetworkError");
                (0, eval)(text);
            }
        });
        handlers(globalThis, "message", "messageerror");
        answers.set(0, (message) => {
            hand(globalThis, message);
            return true;
        });
    }
