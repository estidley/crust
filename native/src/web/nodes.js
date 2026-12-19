    let hasBaseElement = false;
    // --- document.title ------------------------------------------------------
    const title = Object.getOwnPropertyDescriptor(documentProto, "title");
    if (title && !title.set) {
        Object.defineProperty(documentProto, "title", { ...title, get() {
            const element = document.querySelector("head title");
            return element ? element.textContent.trim().replace(/\s+/g, " ") : "";
        }, set(text) {
            let element = document.querySelector("head title");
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
        trees.define(element);
        for (const name of definition.watched) {
            const value = element.getAttribute(name);
            if (value !== null) element.attributeChangedCallback?.(name, null, value, null);
        }
    };
    const withChildren = (node) => {
        const list = node.querySelectorAll ? [node, ...node.querySelectorAll("*")] : [node];
        if (!shadows) return list;
        return list.flatMap((one) => [one, ...(shadows.of(one) ? withChildren(shadows.of(one)).slice(1) : [])]);
    };
    const report = (record) => { for (const observer of observers) observer.consider(record); };
    const changed = (parent, before, after) => {
        const addedNodes = after.filter((node) => !before.includes(node));
        const removedNodes = before.filter((node) => !after.includes(node));
        if (!addedNodes.length && !removedNodes.length) return;
        settle();
        if (definitions.size) {
            for (const node of removedNodes.flatMap(withChildren)) if (upgraded.has(node)) node.disconnectedCallback?.();
            if (parent.isConnected) for (const node of addedNodes.flatMap(withChildren)) {
                upgrade(node);
                if (upgraded.has(node)) node.connectedCallback?.();
            }
        }
        report({ type: "childList", target: parent, addedNodes, removedNodes, attributeName: null, oldValue: null, previousSibling: null, nextSibling: null });
    };
    const track = (proto, name, parents) => {
        const own = proto && Object.getOwnPropertyDescriptor(proto, name);
        const watch = (original) => function (...values) {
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
    let tracking = false;
    /** Following every change takes time, so it starts with the first page script that needs it. */
    const trackChanges = () => {
        if (tracking) return;
        tracking = true;
        for (const proto of new Set([nodeProto, elementProto, documentProto])) {
            for (const name of ["appendChild", "insertBefore", "replaceChild", "removeChild", "append", "prepend", "replaceChildren", "innerHTML", "textContent"]) track(proto, name, inside);
            for (const name of ["before", "after", "remove", "replaceWith"]) track(proto, name, beside);
        }
    };
    /** `elements.js`, `canvas.js` and `media.js` only care about a handful of attributes. */
    let noticed = () => {};
    const maybeNoticed = (element, key) => {
        if (key === "src" || key === "width" || key === "height" || key === "loop" || key === "poster" || key.startsWith("on")) {
            noticed(element, key);
        }
    };
    for (const name of ["setAttribute", "removeAttribute"]) {
        const original = elementProto[name];
        elementProto[name] = function (key, value) {
            key = String(key);
            if (!tracking) {
                original.call(this, key, value);
                return maybeNoticed(this, key);
            }
            const oldValue = this.getAttribute(key);
            original.call(this, key, value);
            maybeNoticed(this, key);
            if (key === "slot" || key === "name") settle();
            const definition = upgraded.has(this) && definitions.get(this.localName);
            if (definition && definition.watched.includes(key)) this.attributeChangedCallback?.(key, oldValue, this.getAttribute(key), null);
            report({ type: "attributes", target: this, attributeName: key, oldValue, addedNodes: [], removedNodes: [], previousSibling: null, nextSibling: null });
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
            trackChanges();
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
    if (missing("customElements")) {
        const create = document.createElement;
        documentProto.createElement = function (name, options) {
            if (String(name).toLowerCase() === "base") hasBaseElement = true;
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
            trees.define(element);
            return Object.setPrototypeOf(element, type.prototype);
        };
        HTMLElement.prototype = elementProto;
        add("HTMLElement", HTMLElement);
        add("customElements", {
            define(name, type) {
                if (definitions.has(name) || names.has(type)) throw new DOMException(`${name} is already defined`, "NotSupportedError");
                definitions.set(name, { type, watched: [...(type.observedAttributes ?? [])] });
                trackChanges();
                names.set(type, name);
                const around = [document, ...(shadows?.roots() ?? [])];
                for (const element of around.flatMap((root) => [...root.querySelectorAll(name)])) {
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

