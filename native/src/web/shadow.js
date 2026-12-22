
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

    const shadowProto = Object.create(fragmentProto);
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
        // Looked up every time, because following changes replaces it.
        get innerHTML() { return Reflect.get(elementProto, "innerHTML", this); },
        set innerHTML(html) { Reflect.set(elementProto, "innerHTML", html, this); },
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
        getHTML(options) { return serializeHTML(this, options); },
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
    const escapeAttr = (text) => String(text).replace(/&/g, "&amp;").replace(/"/g, "&quot;");
    const voidElements = new Set(["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"]);
    const serializeNode = (node, serializable, extraRoots) => {
        if (node.nodeType === 3) return node.textContent.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
        if (node.nodeType === 8) return `<!--${node.textContent}-->`;
        if (node.nodeType !== 1) return "";
        const tag = node.localName;
        let attrs = "";
        for (const attr of [...(node.attributes ?? [])]) attrs += ` ${attr.name}="${escapeAttr(attr.value)}"`;
        if (voidElements.has(tag)) return `<${tag}${attrs}>`;
        let inner = "";
        const root = shadowOf.get(node);
        if (root) {
            const meta = shadowRoots.get(root);
            if ((serializable && meta.serializable) || extraRoots.has(root)) {
                let tAttrs = ` shadowrootmode="${meta.mode}"`;
                if (meta.delegatesFocus) tAttrs += ' shadowrootdelegatesfocus=""';
                if (meta.clonable) tAttrs += ' shadowrootclonable=""';
                if (meta.serializable) tAttrs += ' shadowrootserializable=""';
                inner += `<template${tAttrs}>${serializeChildren(root, serializable, extraRoots)}</template>`;
            }
        }
        inner += serializeChildren(node, serializable, extraRoots);
        return `<${tag}${attrs}>${inner}</${tag}>`;
    };
    const serializeChildren = (container, serializable, extraRoots) => {
        let out = "";
        for (const child of [...container.childNodes]) out += serializeNode(child, serializable, extraRoots);
        return out;
    };
    const serializeHTML = (target, options = {}) => {
        const serializable = Boolean(options?.serializableShadowRoots);
        const extraRoots = new Set(Array.isArray(options?.shadowRoots) ? options.shadowRoots : []);
        return serializeChildren(target, serializable, extraRoots);
    };

    const rawCloneNode = nodeProto.cloneNode;
    const cloneShadowInto = (source, target) => {
        if (source.nodeType !== 1) return;
        const root = shadowOf.get(source);
        if (root) {
            const meta = shadowRoots.get(root);
            if (meta.clonable) {
                const copy = attach(target, {
                    mode: meta.mode,
                    delegatesFocus: meta.delegatesFocus,
                    slotAssignment: meta.slotAssignment,
                    clonable: meta.clonable,
                    serializable: meta.serializable,
                }, false);
                for (const child of [...root.childNodes]) copy.append(cloneWithShadows(child, true));
            }
        }
        const srcKids = [...source.childNodes];
        const dstKids = [...target.childNodes];
        for (let i = 0; i < srcKids.length && i < dstKids.length; i++) cloneShadowInto(srcKids[i], dstKids[i]);
    };
    const cloneWithShadows = (node, deep) => {
        const copy = rawCloneNode.call(node, Boolean(deep));
        if (deep) cloneShadowInto(node, copy);
        return copy;
    };

    const rawFocus = elementProto.focus;
    const isFocusable = (el) => {
        if (!el || el.nodeType !== 1 || el.hasAttribute("disabled") || el.hidden) return false;
        const tag = el.localName;
        if (["input", "button", "select", "textarea", "summary", "iframe"].includes(tag)) return true;
        if ((tag === "a" || tag === "area") && el.hasAttribute("href")) return true;
        if (el.hasAttribute("tabindex") && !Number.isNaN(Number(el.getAttribute("tabindex")))) return true;
        if (el.isContentEditable) return true;
        const root = shadowOf.get(el);
        return Boolean(root && shadowRoots.get(root).delegatesFocus);
    };
    const findFirstFocusable = (root) => {
        for (const el of root.querySelectorAll("*")) {
            if (isFocusable(el)) return el;
        }
        return null;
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
        getHTML(options) { return serializeHTML(this, options); },
        focus(options) {
            const root = shadowOf.get(this);
            if (root && shadowRoots.get(root).delegatesFocus) {
                const target = findFirstFocusable(root);
                if (target) return target.focus(options);
            }
            return rawFocus?.call(this, options);
        },
    });
    define(nodeProto, {
        cloneNode(deep = false) { return cloneWithShadows(this, deep); },
        get assignedSlot() { return shadowRoots.size ? slotOf(this) : null; },
        getRootNode(options) {
            let root = rootOf(this);
            while (options?.composed && shadowRoots.has(root)) root = rootOf(shadowRoots.get(root).host);
            return root;
        },
    });
    const rawImportNode = documentProto.importNode;
    if (rawImportNode) {
        define(documentProto, {
            importNode(node, deep = false) {
                const copy = rawImportNode.call(this, node, Boolean(deep));
                if (deep) cloneShadowInto(node, copy);
                return copy;
            },
        });
    }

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
