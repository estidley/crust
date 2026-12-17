
    // --- Shadow trees ---------------------------------------------------------
    // The engine keeps the trees and puts nodes into slots. This is what scripts
    // see of it, and how events find their way out of a tree.
    const trees = globalThis.__blitz_shadow;
    delete globalThis.__blitz_shadow;
    const shadowRoots = new Map();
    const shadowOf = new WeakMap();
    const rootOf = (node) => {
        for (let parent = node.parentNode; parent; parent = node.parentNode) node = parent;
        return node;
    };
    /** Whether a node is in a shadow tree, or in one that is inside of it. */
    const isInside = (root, node) => {
        for (; node?.nodeType; node = shadowRoots.get(rootOf(node))?.host) if (rootOf(node) === root) return true;
        return false;
    };
    /** Those who are not in a shadow tree themselves see its host instead of what is in it. */
    const seenFrom = (viewer, node) => {
        while (node?.nodeType) {
            const root = rootOf(node);
            if (!shadowRoots.has(root) || isInside(root, viewer)) break;
            node = shadowRoots.get(root).host;
        }
        return node;
    };
    const sight = {
        seenFrom,
        next(node, target, composed) {
            const own = shadowRoots.get(node);
            if (own) return composed || node !== rootOf(target) ? own.host : null;
            return (node.nodeType && trees.slotOf(node)) || node.parentNode;
        },
        /** Scripts outside of a closed tree don't hear about what is in it. */
        visible: (path, viewer) => path.filter((node) => {
            for (let root = node.nodeType && rootOf(node); shadowRoots.has(root); root = rootOf(shadowRoots.get(root).host)) {
                if (shadowRoots.get(root).mode === "closed" && !isInside(root, viewer)) return false;
            }
            return true;
        }),
        of: (node) => shadowOf.get(node),
        roots: () => [...shadowRoots.keys()].filter((root) => root.isConnected),
    };

    const shadowProto = Object.create(elementProto);
    const own = (root) => {
        if (!shadowRoots.has(root)) throw new TypeError("This is not a shadow root");
        return shadowRoots.get(root);
    };
    const define = (proto, members) => {
        for (const [name, member] of Object.entries(Object.getOwnPropertyDescriptors(members))) Object.defineProperty(proto, name, { ...member, enumerable: false });
    };
    const focused = Object.getOwnPropertyDescriptor(documentProto, "activeElement");
    const atPoint = documentProto.elementFromPoint;
    const allAtPoint = documentProto.elementsFromPoint;
    const pointed = (viewer, x, y) => {
        const found = seenFrom(viewer, atPoint.call(document, x, y));
        return found && rootOf(found) === viewer ? found : null;
    };
    define(documentProto, {
        get activeElement() { return seenFrom(this, focused.get.call(this)) ?? this.body; },
        elementFromPoint(x, y) { return pointed(this, x, y); },
        elementsFromPoint(x, y) { return [...new Set(allAtPoint.call(this, x, y).map((element) => seenFrom(this, element)))]; },
    });
    define(shadowProto, {
        get host() { return own(this).host; },
        get mode() { return own(this).mode; },
        get delegatesFocus() { return own(this).delegatesFocus; },
        get slotAssignment() { return own(this).slotAssignment; },
        get clonable() { return own(this).clonable; },
        get serializable() { return own(this).serializable; },
        get shadowRoot() { return undefined; },
        get activeElement() {
            const element = focused.get.call(document);
            const found = element && seenFrom(this, element);
            return found && rootOf(found) === this ? found : null;
        },
        get styleSheets() { return [...this.querySelectorAll("style, link[rel~=stylesheet]")].map((element) => element.sheet).filter(Boolean); },
        getElementById(id) { return this.querySelector(`#${CSS.escape(String(id))}`); },
        elementFromPoint(x, y) { return pointed(this, x, y); },
        elementsFromPoint(x, y) { return [...new Set(allAtPoint.call(document, x, y).map((element) => seenFrom(this, element)))].filter((element) => rootOf(element) === this); },
        setHTMLUnsafe(html) { this.innerHTML = html; declared(this); },
        getHTML() { return this.innerHTML; },
        cloneNode() { throw new DOMException("Shadow roots can't be copied", "NotSupportedError"); },
        toString() { return "[object ShadowRoot]"; },
    });
    function ShadowRoot() { throw new TypeError("Illegal constructor"); }
    ShadowRoot.prototype = shadowProto;
    Object.defineProperty(shadowProto, "constructor", { value: ShadowRoot, writable: true, configurable: true });
    Object.defineProperty(shadowProto, Symbol.toStringTag, { value: "ShadowRoot", configurable: true });
    add("ShadowRoot", ShadowRoot);

    const mayHost = new Set(["article", "aside", "blockquote", "body", "div", "footer", "h1", "h2", "h3", "h4", "h5", "h6", "header", "main", "nav", "p", "section", "span"]);
    const attach = (host, options, isDeclared) => {
        const { mode, delegatesFocus = false, slotAssignment = "named", clonable = false, serializable = false } = options ?? {};
        if (mode !== "open" && mode !== "closed") throw new TypeError("A shadow root is open or closed");
        if (!mayHost.has(host.localName) && !host.localName.includes("-")) throw new DOMException(`<${host.localName}> can't have a shadow root`, "NotSupportedError");
        const old = shadowOf.get(host);
        if (old) {
            // The element's script takes over what the page's text began.
            const was = shadowRoots.get(old);
            if (!was.isDeclared || was.mode !== mode) throw new DOMException("This element already has a shadow root", "NotSupportedError");
            was.isDeclared = false;
            old.replaceChildren();
            return old;
        }
        const root = Object.setPrototypeOf(trees.attach(host, slotAssignment === "manual"), shadowProto);
        shadowRoots.set(root, { host, mode, delegatesFocus: Boolean(delegatesFocus), slotAssignment, clonable: Boolean(clonable), serializable: Boolean(serializable), isDeclared, sheets: [] });
        shadowOf.set(host, root);
        shadows = sight;
        trackChanges();
        settle();
        return root;
    };
    /** Shadow trees that are written down in the page's text. */
    const declared = (around) => {
        for (const template of around.querySelectorAll("template[shadowrootmode]")) {
            const host = template.parentNode;
            const mode = template.getAttribute("shadowrootmode").toLowerCase();
            if ((mode !== "open" && mode !== "closed") || host?.nodeType !== 1 || shadowOf.has(host)) continue;
            const root = attach(host, {
                mode,
                delegatesFocus: template.hasAttribute("shadowrootdelegatesfocus"),
                clonable: template.hasAttribute("shadowrootclonable"),
                serializable: template.hasAttribute("shadowrootserializable"),
            }, true);
            root.append(template.content);
            template.remove();
            declared(root);
        }
    };

    // A slot tells when what is in it has changed, once for all changes of a script.
    let settling = false;
    settle = () => {
        if (settling || !shadowRoots.size) return;
        settling = true;
        queueMicrotask(() => {
            settling = false;
            for (const slot of trees.changes()) dispatch(slot, new Event("slotchange", { bubbles: true }));
        });
    };
    const content = (slot, deep) => {
        if (slot.localName !== "slot") throw new TypeError("This is not a slot");
        const nodes = trees.assigned(slot);
        if (!deep || !shadowRoots.has(rootOf(slot))) return nodes;
        const shown = nodes.length ? nodes : [...slot.childNodes].filter((node) => node.nodeType === 1 || node.nodeType === 3);
        return shown.flatMap((node) => (node.localName === "slot" && shadowRoots.has(rootOf(node)) ? content(node, true) : [node]));
    };
    const slotOf = (node) => {
        const slot = trees.slotOf(node);
        return slot && shadowRoots.get(rootOf(slot))?.mode === "open" ? slot : null;
    };
    define(elementProto, {
        attachShadow(options) { return attach(this, options, false); },
        get shadowRoot() {
            const root = shadowOf.get(this);
            return root && shadowRoots.get(root).mode === "open" ? root : null;
        },
        assignedNodes(options) { return content(this, options?.flatten); },
        assignedElements(options) { return content(this, options?.flatten).filter((node) => node.nodeType === 1); },
        assign(...nodes) {
            trees.assign(this, nodes);
            settle();
        },
        setHTMLUnsafe(html) { this.innerHTML = html; declared(this); },
        getHTML() { return this.innerHTML; },
    });
    define(nodeProto, {
        get assignedSlot() { return shadowRoots.size ? slotOf(this) : null; },
        getRootNode(options) {
            let root = rootOf(this);
            while (options?.composed && shadowRoots.has(root)) root = rootOf(shadowRoots.get(root).host);
            return root;
        },
    });

    // --- Style sheets that scripts make --------------------------------------
    // Each belongs to a <style> element that is in no document.
    const madeSheets = new WeakMap();
    const SheetClass = globalThis.CSSStyleSheet;
    const checkMade = (sheet) => {
        if (!madeSheets.has(sheet)) throw new DOMException("Only style sheets that scripts made can do this", "NotAllowedError");
        return madeSheets.get(sheet);
    };
    const fillSheet = (sheet, text) => {
        const owner = checkMade(sheet);
        // Sheets that scripts make don't load others.
        owner.textContent = String(text).replace(/@import[^;]*;?/gi, "");
        trees.sheet(owner);
    };
    if (SheetClass) {
        const Made = function CSSStyleSheet(options = {}) {
            if (!new.target) throw new TypeError("A style sheet needs new");
            const owner = document.createElement("style");
            const { media, disabled } = options ?? {};
            if (media) owner.setAttribute("media", media.mediaText ?? String(media));
            trees.sheet(owner);
            const sheet = owner.sheet;
            madeSheets.set(sheet, owner);
            if (disabled) sheet.disabled = true;
            return sheet;
        };
        Made.prototype = SheetClass.prototype;
        define(SheetClass.prototype, {
            constructor: Made,
            replaceSync(text) { fillSheet(this, text); },
            async replace(text) {
                fillSheet(this, text);
                return this;
            },
        });
        add("CSSStyleSheet", Made);
        /** Pages both set the whole list and add to it. */
        const adopting = (sheets, root) => {
            const list = [...sheets];
            const apply = () => trees.adopt(root, list.filter(Boolean).map(checkMade));
            list.forEach(checkMade);
            apply();
            return new Proxy(list, {
                set(target, key, value) {
                    if (key !== "length" && typeof key === "string" && /^\d+$/.test(key)) checkMade(value);
                    target[key] = value;
                    apply();
                    return true;
                },
                deleteProperty(target, key) {
                    delete target[key];
                    apply();
                    return true;
                },
            });
        };
        let documentSheets = adopting([], null);
        define(documentProto, {
            get adoptedStyleSheets() { return documentSheets; },
            set adoptedStyleSheets(sheets) { documentSheets = adopting(sheets, null); },
        });
        define(shadowProto, {
            get adoptedStyleSheets() { return (own(this).adopted ??= adopting([], this)); },
            set adoptedStyleSheets(sheets) { own(this).adopted = adopting(sheets, this); },
        });
    }
    declared(document);
