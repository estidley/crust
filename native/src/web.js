// Browser features the script engine doesn't have yet. Runs before a page's own
// scripts. Most are only added where they're missing, so they step aside as the
// engine grows.
(() => {
    "use strict";
    const { saved, web } = globalThis.__crust;
    delete globalThis.__crust;
    const send = globalThis.__blitz_send_message;
    const add = (name, value) => Object.defineProperty(globalThis, name, { value, writable: true, configurable: true });
    const missing = (name) => typeof globalThis[name] === "undefined";
    const later = (task) => setTimeout(task, 0);

    const documentProto = Object.getPrototypeOf(document);
    const nodeProto = Object.getPrototypeOf(documentProto);
    const elementProto = document.documentElement ? Object.getPrototypeOf(document.documentElement) : null;

    // --- localStorage and sessionStorage -------------------------------------
    const storage = (items, changed) => {
        const data = new Map(Object.entries(items));
        let size = 0;
        for (const [key, value] of data) size += key.length + value.length;
        const methods = {
            getItem: (key) => data.get(String(key)) ?? null,
            setItem(key, value) {
                key = String(key);
                value = String(value);
                const old = data.has(key) ? key.length + data.get(key).length : 0;
                const next = size - old + key.length + value.length;
                if (next > 2500000) throw new DOMException("Storage is full", "QuotaExceededError");
                size = next;
                data.set(key, value);
                changed(data);
            },
            removeItem(key) {
                key = String(key);
                if (!data.has(key)) return;
                size -= key.length + data.get(key).length;
                data.delete(key);
                changed(data);
            },
            clear() {
                size = 0;
                data.clear();
                changed(data);
            },
            key: (index) => [...data.keys()][index] ?? null,
        };
        return new Proxy(methods, {
            get: (target, key) => (key === "length" ? data.size : key in target ? target[key] : data.get(key)),
            set: (target, key, value) => (target.setItem(key, value), true),
            has: (target, key) => key in target || data.has(key),
            deleteProperty: (target, key) => (target.removeItem(key), true),
            ownKeys: () => [...data.keys()],
            getOwnPropertyDescriptor: (_, key) =>
                data.has(key) ? { value: data.get(key), writable: true, enumerable: true, configurable: true } : undefined,
        });
    };
    if (web && missing("localStorage")) {
        let waiting = false;
        add("localStorage", storage(saved, (data) => {
            if (waiting) return;
            waiting = true;
            queueMicrotask(() => {
                waiting = false;
                send("storage:" + JSON.stringify(Object.fromEntries(data)));
            });
        }));
        add("sessionStorage", storage({}, () => {}));
    }

    // --- Events that scripts make themselves ---------------------------------
    const state = new WeakMap();
    class Event {
        static NONE = 0;
        static CAPTURING_PHASE = 1;
        static AT_TARGET = 2;
        static BUBBLING_PHASE = 3;
        constructor(type, init = {}) {
            if (arguments.length === 0) throw new TypeError("An event needs a type");
            state.set(this, { target: null, current: null, phase: 0, path: [], stopped: false, stoppedNow: false, prevented: false });
            this.type = String(type);
            this.bubbles = Boolean(init?.bubbles);
            this.cancelable = Boolean(init?.cancelable);
            this.composed = Boolean(init?.composed);
            this.isTrusted = false;
            this.timeStamp = performance.now();
        }
        get target() { return state.get(this).target; }
        get srcElement() { return state.get(this).target; }
        get currentTarget() { return state.get(this).current; }
        get eventPhase() { return state.get(this).phase; }
        get defaultPrevented() { return state.get(this).prevented; }
        get returnValue() { return !state.get(this).prevented; }
        get cancelBubble() { return state.get(this).stopped; }
        composedPath() { return [...state.get(this).path]; }
        preventDefault() { if (this.cancelable) state.get(this).prevented = true; }
        stopPropagation() { state.get(this).stopped = true; }
        stopImmediatePropagation() {
            const own = state.get(this);
            own.stopped = own.stoppedNow = true;
        }
        initEvent(type, bubbles = false, cancelable = false) {
            this.type = String(type);
            this.bubbles = Boolean(bubbles);
            this.cancelable = Boolean(cancelable);
        }
    }
    add("Event", Event);
    const kind = (name, parent, fields) => {
        const made = { [name]: class extends parent {
            constructor(type, init = {}) {
                super(type, init);
                for (const key of Object.keys(fields)) this[key] = init?.[key] ?? fields[key];
            }
        } }[name];
        add(name, made);
        return made;
    };
    const keys = { ctrlKey: false, shiftKey: false, altKey: false, metaKey: false };
    const Custom = kind("CustomEvent", Event, { detail: null });
    Custom.prototype.initCustomEvent = function (type, bubbles, cancelable, detail) {
        this.initEvent(type, bubbles, cancelable);
        this.detail = detail ?? null;
    };
    const Ui = kind("UIEvent", Event, { detail: 0, view: null });
    const Mouse = kind("MouseEvent", Ui, {
        ...keys, button: 0, buttons: 0, clientX: 0, clientY: 0, pageX: 0, pageY: 0, screenX: 0, screenY: 0,
        offsetX: 0, offsetY: 0, movementX: 0, movementY: 0, relatedTarget: null,
    });
    kind("PointerEvent", Mouse, { pointerId: 0, pointerType: "", width: 1, height: 1, pressure: 0, isPrimary: false });
    kind("WheelEvent", Mouse, { deltaX: 0, deltaY: 0, deltaZ: 0, deltaMode: 0 });
    kind("KeyboardEvent", Ui, { ...keys, key: "", code: "", location: 0, repeat: false, isComposing: false, keyCode: 0, which: 0 });
    kind("InputEvent", Ui, { data: null, inputType: "", isComposing: false });
    kind("CompositionEvent", Ui, { data: "" });
    kind("FocusEvent", Ui, { relatedTarget: null });
    kind("SubmitEvent", Event, { submitter: null });
    kind("MessageEvent", Event, { data: null, origin: "", lastEventId: "", source: null, ports: [] });
    kind("ErrorEvent", Event, { message: "", filename: "", lineno: 0, colno: 0, error: null });
    kind("ProgressEvent", Event, { lengthComputable: false, loaded: 0, total: 0 });
    kind("StorageEvent", Event, { key: null, oldValue: null, newValue: null, url: "", storageArea: null });
    kind("PopStateEvent", Event, { state: null });
    kind("HashChangeEvent", Event, { oldURL: "", newURL: "" });
    kind("AnimationEvent", Event, { animationName: "", elapsedTime: 0, pseudoElement: "" });
    kind("TransitionEvent", Event, { propertyName: "", elapsedTime: 0, pseudoElement: "" });

    const listeners = new WeakMap();
    const isCapture = (options) => Boolean(options && typeof options === "object" ? options.capture : options);
    const remember = (target, type, callback, options) => {
        if (!callback) return;
        let types = listeners.get(target);
        if (!types) listeners.set(target, (types = new Map()));
        const list = types.get(type) ?? [];
        const capture = isCapture(options);
        if (list.some((entry) => entry.callback === callback && entry.capture === capture)) return;
        types.set(type, [...list, { callback, capture, once: Boolean(options?.once) }]);
    };
    const forget = (target, type, callback, options) => {
        const types = listeners.get(target);
        const list = types?.get(type);
        const capture = isCapture(options);
        if (list) types.set(type, list.filter((entry) => entry.callback !== callback || entry.capture !== capture));
    };
    const call = (target, event, phase) => {
        const own = state.get(event);
        own.current = target;
        own.phase = phase;
        const run = (callback) => {
            try {
                if (typeof callback === "function") callback.call(target, event);
                else callback.handleEvent(event);
            } catch (error) {
                later(() => { throw error; });
            }
        };
        for (const entry of listeners.get(target)?.get(event.type) ?? []) {
            if (own.stoppedNow) return;
            if (phase !== Event.AT_TARGET && entry.capture !== (phase === Event.CAPTURING_PHASE)) continue;
            if (entry.once) target.removeEventListener(event.type, entry.callback, entry.capture);
            run(entry.callback);
        }
        const handler = phase === Event.CAPTURING_PHASE ? null : target["on" + event.type];
        if (typeof handler === "function" && !own.stoppedNow) run(handler);
    };
    const dispatch = (target, event) => {
        const own = state.get(event);
        if (!own) throw new TypeError("dispatchEvent needs an Event");
        const path = [target];
        for (let node = target.parentNode; node; node = node.parentNode) path.push(node);
        if (path.at(-1) === document) path.push(globalThis);
        own.target = target;
        own.path = path;
        own.stopped = own.stoppedNow = false;
        for (const step of path.slice(1).reverse()) if (!own.stopped) call(step, event, Event.CAPTURING_PHASE);
        if (!own.stopped) call(target, event, Event.AT_TARGET);
        if (event.bubbles) for (const step of path.slice(1)) if (!own.stopped) call(step, event, Event.BUBBLING_PHASE);
        own.current = null;
        own.phase = 0;
        return !own.prevented;
    };
    // The engine keeps its own list for real clicks and keys. This one is for
    // events that scripts send.
    const follow = (object) => {
        const { addEventListener, removeEventListener } = object;
        object.addEventListener = function (type, callback, options) {
            remember(this ?? globalThis, String(type), callback, options);
            return addEventListener.call(this, type, callback, options);
        };
        object.removeEventListener = function (type, callback, options) {
            forget(this ?? globalThis, String(type), callback, options);
            return removeEventListener.call(this, type, callback, options);
        };
        object.dispatchEvent = function (event) { return dispatch(this ?? globalThis, event); };
    };
    follow(nodeProto);
    follow(globalThis);
    class EventTarget {
        addEventListener(type, callback, options) { remember(this, String(type), callback, options); }
        removeEventListener(type, callback, options) { forget(this, String(type), callback, options); }
        dispatchEvent(event) { return dispatch(this, event); }
    }
    add("EventTarget", EventTarget);
    document.createEvent = (name) => new (globalThis[name.replace(/^HTMLEvents$|s$/, "")] ?? Event)("");
    if (elementProto && !elementProto.click) {
        elementProto.click = function () { this.dispatchEvent(new Mouse("click", { bubbles: true, cancelable: true, composed: true })); };
    }

    // --- document.title ------------------------------------------------------
    const title = Object.getOwnPropertyDescriptor(documentProto, "title");
    if (title && !title.set) {
        Object.defineProperty(documentProto, "title", { ...title, set(text) {
            let element = document.querySelector("title");
            if (!element) (document.head ?? document.documentElement).appendChild((element = document.createElement("title")));
            element.textContent = String(text);
        } });
    }

    // --- Custom elements and MutationObserver --------------------------------
    const definitions = new Map();
    const names = new Map();
    const waiting = new Map();
    const upgraded = new WeakSet();
    const observers = new Set();
    let upgrading = null;

    const upgrade = (element) => {
        const definition = definitions.get(element.localName);
        if (!definition || upgraded.has(element)) return;
        upgraded.add(element);
        upgrading = element;
        try {
            Reflect.construct(definition.type, []);
        } finally {
            upgrading = null;
        }
        for (const name of definition.watched) {
            const value = element.getAttribute(name);
            if (value !== null) element.attributeChangedCallback?.(name, null, value, null);
        }
    };
    const withChildren = (node) => (node.querySelectorAll ? [node, ...node.querySelectorAll("*")] : [node]);
    const report = (record) => { for (const observer of observers) observer.consider(record); };
    const changed = (parent, before, after) => {
        const addedNodes = after.filter((node) => !before.includes(node));
        const removedNodes = before.filter((node) => !after.includes(node));
        if (!addedNodes.length && !removedNodes.length) return;
        if (definitions.size) {
            for (const node of removedNodes.flatMap(withChildren)) if (upgraded.has(node)) node.disconnectedCallback?.();
            if (parent.isConnected) for (const node of addedNodes.flatMap(withChildren)) {
                upgrade(node);
                if (upgraded.has(node)) node.connectedCallback?.();
            }
        }
        report({ type: "childList", target: parent, addedNodes, removedNodes, attributeName: null, oldValue: null, previousSibling: null, nextSibling: null });
    };
    const busy = () => observers.size > 0 || definitions.size > 0;
    const track = (proto, name, parents) => {
        const own = proto && Object.getOwnPropertyDescriptor(proto, name);
        const watch = (original) => function (...values) {
            if (!busy()) return original.apply(this, values);
            const touched = [...new Set(parents.call(this, ...values).filter(Boolean))];
            const before = touched.map((parent) => [...parent.childNodes]);
            const result = original.apply(this, values);
            touched.forEach((parent, index) => changed(parent, before[index], [...parent.childNodes]));
            return result;
        };
        if (typeof own?.value === "function") Object.defineProperty(proto, name, { ...own, value: watch(own.value) });
        else if (own?.set) Object.defineProperty(proto, name, { ...own, set: watch(own.set) });
    };
    const inside = function (...values) { return [this, ...values.map((value) => value?.parentNode)]; };
    const beside = function (...values) { return [this.parentNode, ...values.map((value) => value?.parentNode)]; };
    for (const proto of new Set([nodeProto, elementProto, documentProto])) {
        for (const name of ["appendChild", "insertBefore", "replaceChild", "removeChild", "append", "prepend", "replaceChildren", "innerHTML", "textContent"]) track(proto, name, inside);
        for (const name of ["before", "after", "remove", "replaceWith"]) track(proto, name, beside);
    }
    for (const name of ["setAttribute", "removeAttribute"]) {
        const original = elementProto?.[name];
        if (!original) continue;
        elementProto[name] = function (key, value) {
            if (!busy()) return original.call(this, key, value);
            const oldValue = this.getAttribute(key);
            const result = original.call(this, key, value);
            const definition = upgraded.has(this) && definitions.get(this.localName);
            if (definition && definition.watched.includes(key)) this.attributeChangedCallback?.(key, oldValue, this.getAttribute(key), null);
            report({ type: "attributes", target: this, attributeName: key, oldValue, addedNodes: [], removedNodes: [], previousSibling: null, nextSibling: null });
            return result;
        };
    }
    if (missing("MutationObserver")) add("MutationObserver", class MutationObserver {
        #callback;
        #targets = new Map();
        #records = [];
        constructor(callback) { this.#callback = callback; }
        observe(target, options = {}) {
            this.#targets.set(target, options);
            observers.add(this);
        }
        disconnect() {
            this.#targets.clear();
            this.#records = [];
            observers.delete(this);
        }
        takeRecords() { return this.#records.splice(0); }
        consider(record) {
            for (const [target, options] of this.#targets) {
                if (target !== record.target && !(options.subtree && target.contains(record.target))) continue;
                if (record.type === "childList" ? !options.childList : !(options.attributes ?? Boolean(options.attributeFilter))) continue;
                if (record.type === "attributes" && options.attributeFilter && !options.attributeFilter.includes(record.attributeName)) continue;
                this.#records.push(record);
                if (this.#records.length === 1) queueMicrotask(() => {
                    const records = this.takeRecords();
                    if (records.length) this.#callback(records, this);
                });
                return;
            }
        }
    });
    if (elementProto && missing("customElements")) {
        const create = document.createElement;
        documentProto.createElement = function (name, options) {
            const element = create.call(this, name, options);
            if (definitions.size) upgrade(element);
            return element;
        };
        const HTMLElement = function HTMLElement() {
            const type = new.target;
            const name = names.get(type);
            if (!name) throw new TypeError("Illegal constructor");
            const element = upgrading ?? create.call(document, name);
            upgrading = null;
            upgraded.add(element);
            return Object.setPrototypeOf(element, type.prototype);
        };
        HTMLElement.prototype = elementProto;
        add("HTMLElement", HTMLElement);
        add("customElements", {
            define(name, type) {
                if (definitions.has(name) || names.has(type)) throw new DOMException(`${name} is already defined`, "NotSupportedError");
                definitions.set(name, { type, watched: [...(type.observedAttributes ?? [])] });
                names.set(type, name);
                for (const element of document.querySelectorAll(name)) {
                    upgrade(element);
                    element.connectedCallback?.();
                }
                waiting.get(name)?.resolve(type);
            },
            get: (name) => definitions.get(name)?.type,
            getName: (type) => names.get(type) ?? null,
            upgrade: (root) => withChildren(root).forEach(upgrade),
            whenDefined(name) {
                if (definitions.has(name)) return Promise.resolve(definitions.get(name).type);
                if (!waiting.has(name)) waiting.set(name, Promise.withResolvers());
                return waiting.get(name).promise;
            },
        });
    }

    // --- Observers that report once ------------------------------------------
    // Everything counts as visible, so pages load their pictures right away.
    if (missing("IntersectionObserver")) add("IntersectionObserver", class IntersectionObserver {
        #callback;
        #targets = new Set();
        constructor(callback, options = {}) {
            this.#callback = callback;
            this.root = options.root ?? null;
            this.rootMargin = options.rootMargin ?? "0px";
            this.thresholds = [options.threshold ?? 0].flat();
        }
        observe(target) {
            this.#targets.add(target);
            later(() => {
                if (!this.#targets.has(target)) return;
                const box = target.getBoundingClientRect();
                const entry = { target, isIntersecting: true, intersectionRatio: 1, boundingClientRect: box, intersectionRect: box, rootBounds: null, time: performance.now() };
                this.#callback([entry], this);
            });
        }
        unobserve(target) { this.#targets.delete(target); }
        disconnect() { this.#targets.clear(); }
        takeRecords() { return []; }
    });
    if (missing("ResizeObserver")) add("ResizeObserver", class ResizeObserver {
        #callback;
        #targets = new Set();
        constructor(callback) { this.#callback = callback; }
        observe(target) {
            this.#targets.add(target);
            later(() => {
                if (!this.#targets.has(target)) return;
                const box = target.getBoundingClientRect();
                const size = [{ inlineSize: box.width, blockSize: box.height }];
                this.#callback([{ target, contentRect: box, contentBoxSize: size, borderBoxSize: size }], this);
            });
        }
        unobserve(target) { this.#targets.delete(target); }
        disconnect() { this.#targets.clear(); }
    });

    // --- XMLHttpRequest, on top of fetch -------------------------------------
    if (missing("XMLHttpRequest")) add("XMLHttpRequest", class XMLHttpRequest extends EventTarget {
        static DONE = 4;
        readyState = 0;
        status = 0;
        statusText = "";
        responseText = "";
        responseURL = "";
        responseType = "";
        timeout = 0;
        withCredentials = false;
        #method = "GET";
        #url = "";
        #stopped = false;
        get response() { return this.responseType === "json" ? JSON.parse(this.responseText || "null") : this.responseText; }
        open(method, url) {
            this.#method = method;
            this.#url = url;
            this.#stopped = false;
            this.#move(1);
        }
        setRequestHeader() {}
        overrideMimeType() {}
        getResponseHeader() { return null; }
        getAllResponseHeaders() { return ""; }
        abort() { this.#stopped = true; }
        send() {
            fetch(this.#url, { method: this.#method }).then(async (reply) => {
                if (this.#stopped) return;
                this.status = reply.status;
                this.statusText = reply.statusText;
                this.responseURL = reply.url;
                this.responseText = await reply.text();
                this.#move(4);
                this.#tell("load");
            }, () => {
                if (this.#stopped) return;
                this.#move(4);
                this.#tell("error");
            });
        }
        #move(to) {
            this.readyState = to;
            this.#tell("readystatechange");
        }
        #tell(type) {
            this.dispatchEvent(new Event(type));
            if (type === "load" || type === "error") this.dispatchEvent(new Event("loadend"));
        }
    });
})();
