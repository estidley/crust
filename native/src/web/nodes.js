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
    const failed = new WeakSet();
    const observers = new Set();
    let upgrading = null;

    // What's in a template belongs to no page, so its elements stay as they are.
    const inert = new WeakSet();
    // A component that fails doesn't stop whatever put it in the page.
    const react = (element, reaction, ...values) => {
        try {
            element[reaction]?.(...values);
        } catch (error) {
            reportError(error);
        }
    };
    const upgrade = (element) => {
        const definition = definitions.get(element.localName);
        if (!definition || upgraded.has(element) || failed.has(element)) return;
        upgraded.add(element);
        upgrading = element;
        try {
            Reflect.construct(definition.type, []);
        } catch (error) {
            upgraded.delete(element);
            failed.add(element);
            reportError(error);
            return;
        } finally {
            upgrading = null;
        }
        trees.define(element);
        for (const name of definition.watched) {
            const value = element.getAttribute(name);
            if (value !== null) react(element, "attributeChangedCallback", name, null, value, null);
        }
    };
    /** Runs the classes of a copy's elements, as soon as it is made. */
    const wake = (copy, deep) => {
        if (definitions.size) (deep ? trees.components(copy) : [copy]).forEach(upgrade);
        return copy;
    };
    /** Who watches a node, and what for. */
    const watchers = new WeakMap();
    let hear;
    const report = (type, target, news) => {
        if (!observers.size) return;
        let record = null;
        const told = new Set();
        for (const node of trees.watched(target)) for (const [observer, wanted] of watchers.get(node) ?? []) {
            if (!wanted[type] || (node !== target && !wanted.subtree) || told.has(observer)) continue;
            if (type === "attributes" && wanted.attributeFilter && !wanted.attributeFilter.includes(news.attributeName)) continue;
            told.add(observer);
            record ??= { type, target, addedNodes: [], removedNodes: [], previousSibling: null, nextSibling: null, attributeName: null, attributeNamespace: null, oldValue: null, ...news };
            hear(observer, record.oldValue === null || wanted[`${type}Old`] ? record : { ...record, oldValue: null });
        }
    };
    const changed = (parent, addedNodes, removedNodes, previousSibling = null, nextSibling = null) => {
        if (!addedNodes.length && !removedNodes.length) return;
        settle();
        if (definitions.size && parent.isConnected) {
            for (const element of removedNodes.flatMap((node) => trees.components(node))) if (upgraded.has(element)) react(element, "disconnectedCallback");
            for (const element of addedNodes.flatMap((node) => trees.components(node))) {
                upgrade(element);
                if (upgraded.has(element)) react(element, "connectedCallback");
            }
        }
        report("childList", parent, { addedNodes, removedNodes, previousSibling, nextSibling });
    };
    const asNode = (value) => value?.nodeType ? value : document.createTextNode(String(value));
    /** The nodes that arrive when this one is put somewhere. */
    const nodesOf = (node) => node?.nodeType === 11 ? [...node.childNodes] : [node];
    const placeOf = (node) => {
        const parent = node?.parentNode;
        return parent && [parent, observers.size ? node.previousSibling : null, observers.size ? node.nextSibling : null];
    };
    const left = (place, node) => { if (place) changed(place[0], [], [node], place[1], place[2]); };
    const cameTo = (parent, nodes, removed = []) => {
        const known = observers.size && nodes.length;
        changed(parent, nodes, removed, known ? nodes[0].previousSibling : null, known ? nodes.at(-1).nextSibling : null);
    };
    const several = (parentOf, removedBy) => (original) => function (...values) {
        const given = values.map(asNode);
        const parent = parentOf(this);
        const nodes = given.flatMap(nodesOf);
        const places = given.map(placeOf);
        const removed = removedBy(this).filter((node) => !nodes.includes(node));
        original.apply(this, given);
        given.forEach((node, index) => left(places[index], node));
        if (parent) cameTo(parent, nodes, removed);
    };
    const whole = (original) => function (value) {
        const matters = observers.size || definitions.size;
        const removed = matters ? [...this.childNodes] : [];
        original.call(this, value);
        if (matters) changed(this, [...this.childNodes], removed);
        else settle();
    };
    const itself = (node) => node;
    const parentOf = (node) => node.parentNode;
    const none = () => [];
    /** What each of these does to the page is known, so nothing has to be compared. */
    const tracked = {
        appendChild: (original) => function (node) {
            const nodes = nodesOf(node), place = placeOf(node);
            const result = original.call(this, node);
            left(place, node);
            cameTo(this, nodes);
            return result;
        },
        insertBefore: (original) => function (node, next) {
            const nodes = nodesOf(node), place = placeOf(node);
            const result = original.call(this, node, next);
            left(place, node);
            cameTo(this, nodes);
            return result;
        },
        replaceChild: (original) => function (node, old) {
            const nodes = nodesOf(node), place = placeOf(node);
            const result = original.call(this, node, old);
            left(place, node);
            cameTo(this, nodes, [old]);
            return result;
        },
        removeChild: (original) => function (node) {
            const place = placeOf(node);
            const result = original.call(this, node);
            left(place, node);
            return result;
        },
        remove: (original) => function () {
            const place = placeOf(this);
            original.call(this);
            left(place, this);
        },
        append: several(itself, none),
        prepend: several(itself, none),
        replaceChildren: several(itself, (node) => [...node.childNodes]),
        before: several(parentOf, none),
        after: several(parentOf, none),
        replaceWith: several(parentOf, (node) => [node]),
        innerHTML: whole,
        textContent: whole,
    };
    let tracking = false;
    /** Following every change takes time, so it starts with the first page script that needs it. */
    const trackChanges = () => {
        if (tracking) return;
        tracking = true;
        const rawText = Object.getOwnPropertyDescriptor(nodeProto, "textContent").set;
        for (const proto of parentProtos) for (const [name, watch] of Object.entries(tracked)) {
            const own = Object.getOwnPropertyDescriptor(proto, name);
            if (typeof own?.value === "function") Object.defineProperty(proto, name, { ...own, value: watch(own.value) });
            else if (own?.set) Object.defineProperty(proto, name, { ...own, set: watch(own.set) });
        }
        // Text has no children. Frameworks change one to be told about it a moment later.
        for (const [proto, name, write] of [[characterProto, "data"], [nodeProto, "nodeValue"], [nodeProto, "textContent", rawText]]) {
            const own = Object.getOwnPropertyDescriptor(proto, name);
            Object.defineProperty(proto, name, { ...own, set(value) {
                if (this.nodeType !== 3 && this.nodeType !== 8) return own.set.call(this, value);
                const oldValue = this.nodeValue;
                (write ?? own.set).call(this, value);
                report("characterData", this, { oldValue });
            } });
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
            if (definition && definition.watched.includes(key)) react(this, "attributeChangedCallback", key, oldValue, this.getAttribute(key), null);
            report("attributes", this, { attributeName: key, oldValue });
        };
    }
    if (missing("MutationObserver")) add("MutationObserver", class MutationObserver {
        #callback;
        #targets = new Set();
        #records = [];
        // Observers hear about changes in the order in which they were made.
        static #made = 0;
        #place = MutationObserver.#made++;
        static {
            const due = [];
            const tell = () => {
                for (const observer of due.splice(0).sort((one, other) => one.#place - other.#place)) {
                    const records = observer.takeRecords();
                    if (!records.length) continue;
                    try { observer.#callback.call(observer, records, observer); } catch (error) { reportError(error); }
                }
            };
            hear = (observer, record) => {
                if (observer.#records.push(record) === 1 && due.push(observer) === 1) queueMicrotask(tell);
            };
        }
        constructor(callback) {
            if (typeof callback !== "function") throw new TypeError("A MutationObserver needs a function to call");
            this.#callback = callback;
        }
        observe(target, options = {}) {
            const { childList, subtree, attributeFilter, attributeOldValue, characterDataOldValue } = options;
            const wanted = {
                childList: Boolean(childList),
                subtree: Boolean(subtree),
                attributes: Boolean(options.attributes ?? (attributeFilter || attributeOldValue)),
                attributeFilter: attributeFilter && [...attributeFilter],
                attributesOld: Boolean(attributeOldValue),
                characterData: Boolean(options.characterData ?? characterDataOldValue),
                characterDataOld: Boolean(characterDataOldValue),
            };
            if (!target?.nodeType) throw new TypeError("Only nodes can be observed");
            if (!wanted.childList && !wanted.attributes && !wanted.characterData) throw new TypeError("At least one of childList, attributes and characterData has to be observed");
            if (!watchers.has(target)) watchers.set(target, new Map());
            watchers.get(target).set(this, wanted);
            trees.watch(target);
            this.#targets.add(target);
            observers.add(this);
            trackChanges();
        }
        disconnect() {
            for (const target of this.#targets) watchers.get(target).delete(this);
            this.#targets.clear();
            this.#records = [];
            observers.delete(this);
        }
        takeRecords() { return this.#records.splice(0); }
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
        HTMLElement.prototype = htmlProto;
        Object.defineProperty(htmlProto, "constructor", { value: HTMLElement, writable: true, configurable: true });
        add("HTMLElement", HTMLElement);
        add("customElements", {
            define(name, type) {
                if (definitions.has(name) || names.has(type)) throw new DOMException(`${name} is already defined`, "NotSupportedError");
                definitions.set(name, { type, watched: [...(type.observedAttributes ?? [])] });
                trackChanges();
                names.set(type, name);
                for (const element of trees.components(document, name)) {
                    upgrade(element);
                    if (upgraded.has(element)) react(element, "connectedCallback");
                }
                waiting.get(name)?.resolve(type);
            },
            get: (name) => definitions.get(name)?.type,
            getName: (type) => names.get(type) ?? null,
            upgrade: (root) => trees.components(root).forEach(upgrade),
            whenDefined(name) {
                if (definitions.has(name)) return Promise.resolve(definitions.get(name).type);
                if (!waiting.has(name)) waiting.set(name, Promise.withResolvers());
                return waiting.get(name).promise;
            },
        });
    }

    // --- Observers of places and sizes ---------------------------------------
    // The page is told when its layout may have changed. Nothing is compared as long as it doesn't.
    const sizeWatchers = new Map();
    const placeWatchers = new Map();
    /** Has every observer compare first, so that none of them sees what another one's page code did. */
    const compareAll = (watchers) => {
        const news = [...watchers].filter(([, { compare }]) => compare());
        for (const [observer, { take }] of news) {
            const records = take();
            if (!records.length) continue;
            try { callbacks.get(observer).call(observer, records, observer); } catch (error) { reportError(error); }
        }
    };
    const callbacks = new WeakMap();
    let looksSoon = false;
    function lookAround() {
        looksSoon = false;
        compareAll(sizeWatchers);
        compareAll(placeWatchers);
    }
    const watch = (watchers, observer, compare, take) => {
        watchers.set(observer, { compare, take });
        tools.observeLayout();
        // The first report comes without a change.
        if (looksSoon) return;
        looksSoon = true;
        later(lookAround);
    };
    const mustBe = (value, kind, name) => { if (!(value instanceof kind)) throw new TypeError(`${name}: that is not ${kind.name === "Function" ? "a function" : "an element"}`); };

    if (missing("IntersectionObserverEntry")) add("IntersectionObserverEntry", class IntersectionObserverEntry {
        #about;
        constructor(about) { this.#about = about; }
        get time() { return this.#about.time; }
        get target() { return this.#about.target; }
        get rootBounds() { return this.#about.rootBounds; }
        get boundingClientRect() { return this.#about.boundingClientRect; }
        get intersectionRect() { return this.#about.intersectionRect; }
        get isIntersecting() { return this.#about.isIntersecting; }
        get intersectionRatio() { return this.#about.intersectionRatio; }
    });
    const SIDE = /^([-+]?(?:\d+\.?\d*|\.\d+)(?:e[-+]?\d+)?)(px|%)$/i;
    const sides = (text) => {
        const list = String(text).trim().split(/\s+/).map((side) => {
            const [, size, unit] = SIDE.exec(side) ?? (Number(side) === 0 ? [side, 0, "px"] : []);
            if (size === undefined) throw new DOMException("rootMargin must be in pixels or percent", "SyntaxError");
            return [Number(size), unit];
        });
        if (list.length > 4) throw new DOMException("rootMargin has too many parts", "SyntaxError");
        const [top, right = top, bottom = top, left = right] = list;
        return [top, right, bottom, left];
    };
    if (missing("IntersectionObserver")) add("IntersectionObserver", class IntersectionObserver {
        #root;
        #margins;
        #thresholds;
        #records = [];
        /** What was last reported of each target: the number of thresholds it reached, or -1. */
        #targets = new Map();
        constructor(callback, options) {
            mustBe(callback, Function, "IntersectionObserver");
            const { root = null, rootMargin = "0px", threshold = 0 } = options ?? {};
            if (root !== null && !(root instanceof Element) && !(root instanceof Document)) throw new TypeError("IntersectionObserver: the root is not an element");
            this.#root = root;
            this.#margins = sides(rootMargin);
            this.#thresholds = (typeof threshold === "object" && threshold ? [...threshold] : [threshold]).map(Number).sort((a, b) => a - b);
            if (!this.#thresholds.length) this.#thresholds.push(0);
            if (!this.#thresholds.every((part) => part >= 0 && part <= 1)) throw new RangeError("IntersectionObserver: thresholds go from 0 to 1");
            callbacks.set(this, callback);
        }
        get root() { return this.#root; }
        get rootMargin() { return this.#margins.map(([size, unit]) => size + unit).join(" "); }
        get thresholds() { return Object.freeze([...this.#thresholds]); }
        #see(target, whole) {
            const [[top, a], [right, b], [bottom, c], [left, d]] = this.#margins;
            const parts = (a === "%") | (b === "%") << 1 | (c === "%") << 2 | (d === "%") << 3;
            return tools.sighting(target, this.#root instanceof Element ? this.#root : null, top, right, bottom, left, parts, whole);
        }
        #compare() {
            for (const [target, before] of this.#targets) {
                const ratio = this.#see(target, false);
                const touches = ratio >= 0;
                let reached = -1;
                if (touches) {
                    reached = this.#thresholds.findIndex((part) => part > ratio);
                    if (reached < 0) reached = this.#thresholds.length;
                }
                if (reached === before) continue;
                this.#targets.set(target, reached);
                const all = this.#see(target, true);
                const rect = (at) => new DOMRectReadOnly(all[at], all[at + 1], all[at + 2], all[at + 3]);
                this.#records.push(new IntersectionObserverEntry({
                    time: performance.now(),
                    target,
                    boundingClientRect: rect(0),
                    intersectionRect: rect(4),
                    rootBounds: rect(8),
                    isIntersecting: touches,
                    intersectionRatio: touches ? ratio : 0,
                }));
            }
            return this.#records.length;
        }
        observe(target) {
            mustBe(target, Element, "IntersectionObserver");
            if (this.#targets.has(target)) return;
            this.#targets.set(target, null);
            watch(placeWatchers, this, () => this.#compare(), () => this.#records.splice(0));
        }
        unobserve(target) {
            mustBe(target, Element, "IntersectionObserver");
            this.#targets.delete(target);
            if (!this.#targets.size) placeWatchers.delete(this);
        }
        disconnect() {
            this.#targets.clear();
            placeWatchers.delete(this);
        }
        takeRecords() { return this.#records.splice(0); }
    });

    const ours = {};
    const onlyOurs = (key) => { if (key !== ours) throw new TypeError("Illegal constructor"); };
    if (missing("ResizeObserverSize")) add("ResizeObserverSize", class ResizeObserverSize {
        #size;
        constructor(key, size) { onlyOurs(key); this.#size = size; }
        get inlineSize() { return this.#size[0]; }
        get blockSize() { return this.#size[1]; }
    });
    if (missing("ResizeObserverEntry")) add("ResizeObserverEntry", class ResizeObserverEntry {
        #target;
        #contentRect;
        #sizes;
        constructor(key, target, [width, height, outerWidth, outerHeight, left, top]) {
            onlyOurs(key);
            const size = (...size) => Object.freeze([new ResizeObserverSize(ours, size)]);
            this.#target = target;
            this.#contentRect = new DOMRectReadOnly(left, top, width, height);
            this.#sizes = [size(width, height), size(outerWidth, outerHeight), size(Math.round(width * devicePixelRatio), Math.round(height * devicePixelRatio))];
        }
        get target() { return this.#target; }
        get contentRect() { return this.#contentRect; }
        get contentBoxSize() { return this.#sizes[0]; }
        get borderBoxSize() { return this.#sizes[1]; }
        get devicePixelContentBoxSize() { return this.#sizes[2]; }
    });
    if (missing("ResizeObserver")) add("ResizeObserver", class ResizeObserver {
        #records = [];
        /** Which box of each target counts, and the size it had. */
        #targets = new Map();
        constructor(callback) {
            mustBe(callback, Function, "ResizeObserver");
            callbacks.set(this, callback);
        }
        #compare() {
            for (const [target, last] of this.#targets) {
                const size = tools.observedSize(target);
                const [width, height] = last.box === "border-box" ? [size[2], size[3]] : size;
                if (width === last.width && height === last.height) continue;
                [last.width, last.height] = [width, height];
                this.#records.push(new ResizeObserverEntry(ours, target, size));
            }
            return this.#records.length;
        }
        observe(target, options) {
            mustBe(target, Element, "ResizeObserver");
            const box = options?.box ?? "content-box";
            if (!["content-box", "border-box", "device-pixel-content-box"].includes(box)) throw new TypeError(`ResizeObserver: there is no ${box}`);
            if (this.#targets.get(target)?.box === box) return;
            this.#targets.set(target, { box, width: 0, height: 0 });
            watch(sizeWatchers, this, () => this.#compare(), () => this.#records.splice(0));
        }
        unobserve(target) {
            mustBe(target, Element, "ResizeObserver");
            this.#targets.delete(target);
            if (!this.#targets.size) sizeWatchers.delete(this);
        }
        disconnect() {
            this.#targets.clear();
            sizeWatchers.delete(this);
        }
    });

