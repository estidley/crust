
    // What every browser has besides the files above. Nothing here is used by them, so the names
    // stay in this block.
    {
    // --- Lists of words in an attribute, such as classList -------------------
    const SPACES = /[\t\n\f\r ]+/;
    class DOMTokenList {
        #element;
        #attribute;
        #known;
        #text = "";
        #words = [];
        constructor(key, element, attribute, known) {
            onlyOurs(key);
            this.#element = element;
            this.#attribute = attribute;
            this.#known = known;
        }
        /** The words as they are now. The attribute can change without this list. */
        #read() {
            const text = this.#element.getAttribute(this.#attribute) ?? "";
            if (text !== this.#text) {
                this.#text = text;
                this.#words = [...new Set(text.split(SPACES).filter(Boolean))];
            }
            return this.#words;
        }
        #write(words, changed) {
            // Writing the same again only matters to those who watch.
            if (!changed && !observers.size && !upgraded.has(this.#element)) return;
            if (!words.length && !this.#element.hasAttribute(this.#attribute)) return;
            this.#element.setAttribute(this.#attribute, words.join(" "));
        }
        static #check(words) {
            for (let at = 0; at < words.length; at++) {
                const word = words[at] = String(words[at]);
                if (word === "") throw new DOMException("A token can't be empty", "SyntaxError");
                if (SPACES.test(word)) throw new DOMException(`A token can't have spaces: '${word}'`, "InvalidCharacterError");
            }
            return words;
        }
        get length() { return this.#read().length; }
        get value() { return this.#element.getAttribute(this.#attribute) ?? ""; }
        set value(text) { this.#element.setAttribute(this.#attribute, text); }
        item(index) { return this.#read()[index >>> 0] ?? null; }
        contains(word) { return this.#read().includes(String(word)); }
        add(...words) {
            DOMTokenList.#check(words);
            const now = this.#read();
            const all = new Set([...now, ...words]);
            this.#write([...all], all.size !== now.length);
        }
        remove(...words) {
            DOMTokenList.#check(words);
            const now = this.#read();
            const left = now.filter((word) => !words.includes(word));
            this.#write(left, left.length !== now.length);
        }
        toggle(word, force) {
            [word] = DOMTokenList.#check([word]);
            const has = this.#read().includes(word);
            if (has ? force !== undefined && force : force !== undefined && !force) return has;
            if (has) this.remove(word);
            else this.add(word);
            return !has;
        }
        replace(old, word) {
            [old, word] = DOMTokenList.#check([old, word]);
            const now = this.#read();
            if (!now.includes(old)) return false;
            const first = now.findIndex((one) => one === old || one === word);
            this.#write(now.flatMap((one, index) => (index === first ? [word] : one === old || one === word ? [] : [one])), true);
            return true;
        }
        supports(word) {
            if (!this.#known) throw new TypeError(`Nothing says which words ${this.#attribute} can have`);
            return this.#known.includes(String(word).toLowerCase());
        }
        forEach(callback, that) { this.#read().forEach((word, index) => callback.call(that, word, index, this)); }
        entries() { return this.#read().entries(); }
        keys() { return this.#read().keys(); }
        values() { return this.#read().values(); }
        [Symbol.iterator]() { return this.#read().values(); }
        toString() { return this.value; }
    }
    // Only what isn't a member gets here, such as `classList[0]`.
    Object.setPrototypeOf(DOMTokenList.prototype, new Proxy({}, {
        get: (all, name, list) => (typeof name === "string" && /^\d+$/.test(name) ? list.item(name) ?? undefined : Reflect.get(all, name, list)),
    }));
    add("DOMTokenList", DOMTokenList);

    // --- document.all ---------------------------------------------------------
    // Pages compare with it to tell `undefined` from what only looks like it, so without it
    // `undefined !== document.all` gives the wrong answer.
    const NAMED = "a button embed form frame frameset iframe img input map meta object select textarea".split(" ");
    class HTMLAllCollection {
        constructor(key) { onlyOurs(key); }
        get length() { return document.querySelectorAll("*").length; }
        item(which) {
            if (which === undefined) return null;
            return /^\d+$/.test(which) ? document.querySelectorAll("*")[which] ?? null : this.namedItem(which);
        }
        namedItem(name) {
            name = String(name);
            if (!name) return null;
            const text = CSS.escape(name);
            const found = document.querySelectorAll([`#${text}`, ...NAMED.map((kind) => `${kind}[name="${text}"]`)].join(","));
            return found.length > 1 ? found : found[0] ?? null;
        }
        [Symbol.iterator]() { return document.querySelectorAll("*").values(); }
    }
    Object.setPrototypeOf(HTMLAllCollection.prototype, new Proxy({}, {
        get: (all, name, list) => (typeof name === "string" && !(name in all) ? list.item(name) ?? undefined : Reflect.get(all, name, list)),
    }));
    add("HTMLAllCollection", HTMLAllCollection);
    const everything = tools.undetectable(HTMLAllCollection.prototype);
    Object.defineProperty(Object.getPrototypeOf(document), "all", { configurable: true, enumerable: true, get: () => everything });
    const wordLists = (proto, name, attribute, known) => {
        if (!proto) return;
        const made = new WeakMap();
        Object.defineProperty(proto, name, {
            configurable: true,
            get() {
                let list = made.get(this);
                if (!list) made.set(this, list = new DOMTokenList(ours, this, attribute, known));
                return list;
            },
            set(text) { this.setAttribute(attribute, text); },
        });
    };
    const protoOf = (name) => globalThis[name]?.prototype;
    wordLists(elementProto, "classList", "class");
    const LINKS = ["noopener", "noreferrer", "opener"];
    for (const name of ["HTMLAnchorElement", "HTMLAreaElement", "HTMLFormElement"]) wordLists(protoOf(name), "relList", "rel", LINKS);
    wordLists(protoOf("HTMLLinkElement"), "relList", "rel", ["stylesheet", "icon", "preload", "modulepreload", "alternate"]);
    wordLists(protoOf("HTMLIFrameElement"), "sandbox", "sandbox", [
        "allow-downloads", "allow-forms", "allow-modals", "allow-popups", "allow-popups-to-escape-sandbox", "allow-same-origin", "allow-scripts",
        "allow-top-navigation", "allow-top-navigation-by-user-activation",
    ]);

    // --- Attributes that are members too -------------------------------------
    const membersFor = (names, members) => {
        for (const name of names.split(" ")) if (protoOf(name)) extend(protoOf(name), members);
    };
    const textOf = (attribute) => ({ get() { return this.getAttribute(attribute) ?? ""; }, set(value) { this.setAttribute(attribute, value); } });
    const flagOf = (attribute) => ({ get() { return this.hasAttribute(attribute); }, set(value) { this.toggleAttribute(attribute, !!value); } });
    const addressOf = (attribute) => ({
        get() {
            const text = this.getAttribute(attribute);
            if (text === null) return attribute === "formaction" ? document.URL : "";
            try { return new URL(text, document.baseURI).href; } catch { return text; }
        },
        set(value) { this.setAttribute(attribute, value); },
    });
    /** A word out of a few. Anything else counts as `other`, and none at all as `none`. */
    const choiceOf = (attribute, words, other, none = other) => ({
        get() {
            const word = this.getAttribute(attribute)?.toLowerCase();
            return word === undefined ? none : words.includes(word) ? word : other;
        },
        set(value) { this.setAttribute(attribute, value); },
    });
    const numberOf = (attribute, none = 0) => ({
        get() { const number = parseInt(this.getAttribute(attribute), 10); return Number.isNaN(number) ? none : number; },
        set(value) { this.setAttribute(attribute, String(Math.trunc(value) || 0)); },
    });
    const give = (names, kind, list) => {
        for (const entry of list.split(" ")) {
            const [member, attribute = member.toLowerCase()] = entry.split("=");
            for (const name of names.split(" ")) {
                const proto = protoOf(name);
                if (proto && !(member in proto)) Object.defineProperty(proto, member, { ...kind(attribute), configurable: true });
            }
        }
    };
    for (const name of [
        "Atomic", "AutoComplete", "BrailleLabel", "BrailleRoleDescription", "Busy", "Checked", "ColCount", "ColIndex", "ColIndexText", "ColSpan", "Current",
        "Description", "Disabled", "Expanded", "HasPopup", "Hidden", "Invalid", "KeyShortcuts", "Label", "Level", "Live", "Modal", "MultiLine",
        "MultiSelectable", "Orientation", "Placeholder", "PosInSet", "Pressed", "ReadOnly", "Relevant", "Required", "RoleDescription", "RowCount",
        "RowIndex", "RowIndexText", "RowSpan", "Selected", "SetSize", "Sort", "ValueMax", "ValueMin", "ValueNow", "ValueText",
    ]) {
        const attribute = `aria-${name.toLowerCase()}`;
        if (!(`aria${name}` in elementProto)) Object.defineProperty(elementProto, `aria${name}`, {
            configurable: true,
            get() { return this.getAttribute(attribute); },
            set(value) { if (value === null || value === undefined) this.removeAttribute(attribute); else this.setAttribute(attribute, value); },
        });
    }
    give("HTMLElement", (attribute) => ({
        get() {
            const said = this.closest(`[${attribute}]`)?.getAttribute(attribute).toLowerCase();
            return said !== "no";
        },
        set(value) { this.setAttribute(attribute, value ? "yes" : "no"); },
    }), "translate");
    give("HTMLDivElement HTMLParagraphElement HTMLHeadingElement HTMLTableElement HTMLTableRowElement HTMLTableCellElement HTMLImageElement HTMLIFrameElement HTMLHRElement HTMLInputElement HTMLObjectElement HTMLLegendElement", textOf, "align");
    give("HTMLAnchorElement", textOf, "coords hreflang ping rev shape");
    give("HTMLLinkElement", textOf, "hreflang imageSizes imageSrcset rev");
    give("HTMLImageElement HTMLLinkElement HTMLScriptElement", (attribute) => choiceOf(attribute, ["high", "low", "auto"], "auto"), "fetchPriority");
    give("HTMLImageElement", textOf, "border useMap");
    give("HTMLImageElement", addressOf, "longDesc lowsrc");
    give("HTMLImageElement", flagOf, "isMap");
    give("HTMLImageElement", numberOf, "hspace vspace");
    give("HTMLIFrameElement", flagOf, "allowFullscreen");
    give("HTMLIFrameElement", textOf, "frameBorder marginHeight marginWidth scrolling");
    give("HTMLButtonElement HTMLInputElement", addressOf, "formAction");
    give("HTMLButtonElement HTMLInputElement", (attribute) => choiceOf(attribute, ["application/x-www-form-urlencoded", "multipart/form-data", "text/plain"], "application/x-www-form-urlencoded", ""), "formEnctype");
    give("HTMLButtonElement HTMLInputElement", (attribute) => choiceOf(attribute, ["get", "post", "dialog"], "get", ""), "formMethod");
    give("HTMLButtonElement HTMLInputElement", flagOf, "formNoValidate");
    give("HTMLButtonElement HTMLInputElement", textOf, "formTarget");
    give("HTMLInputElement HTMLTextAreaElement", textOf, "dirName");
    give("HTMLInputElement", flagOf, "defaultChecked=checked webkitdirectory");
    give("HTMLInputElement", textOf, "useMap");
    give("HTMLOptionElement", flagOf, "defaultSelected=selected");
    give("HTMLFormElement", textOf, "acceptCharset=accept-charset");
    give("HTMLMetaElement", textOf, "scheme");
    give("HTMLMediaElement", (attribute) => choiceOf(attribute, ["none", "metadata", "auto"], "auto", "metadata"), "preload");
    give("HTMLTableElement", textOf, "bgColor border cellPadding cellSpacing frame rules summary");
    give("HTMLTableRowElement HTMLTableCellElement HTMLBodyElement", textOf, "bgColor");
    give("HTMLTableCellElement", textOf, "abbr axis headers vAlign");
    give("HTMLDialogElement", (attribute) => choiceOf(attribute, ["any", "closerequest", "none"], "auto"), "closedBy");
    membersFor("HTMLImageElement", {
        get x() { return Math.round(this.getBoundingClientRect().x + scrollX); },
        get y() { return Math.round(this.getBoundingClientRect().y + scrollY); },
    });
    membersFor("HTMLLabelElement", {
        get control() {
            const id = this.getAttribute("for");
            const kinds = "button, input:not([type=hidden]), meter, output, progress, select, textarea";
            if (id === null) return this.querySelector(kinds);
            const named = this.getRootNode().getElementById?.(id);
            return named?.matches(kinds) ? named : null;
        },
    });
    membersFor("HTMLTextAreaElement", { get textLength() { return this.value.length; } });
    for (const name of ["HTMLAnchorElement", "HTMLAreaElement"]) if (protoOf(name)) Object.defineProperty(protoOf(name), "toString", { value: function toString() { return this.href; }, writable: true, configurable: true });
    membersFor("HTMLFormElement", {
        get encoding() { return this.enctype; },
        set encoding(value) { this.enctype = value; },
        get length() { return this.elements.length; },
    });
    membersFor("HTMLSelectElement", {
        get length() { return this.options.length; },
        item(index) { return this.options[index] ?? null; },
        namedItem(name) { return [...this.options].find((option) => name && (option.id === name || option.getAttribute("name") === name)) ?? null; },
    });
    for (const [name, list] of [["HTMLFormElement", "elements"], ["HTMLSelectElement", "options"]]) {
        const proto = protoOf(name);
        if (proto && !(Symbol.iterator in proto)) Object.defineProperty(proto, Symbol.iterator, { value() { return [...this[list]].values(); }, writable: true, configurable: true });
    }

    // --- Tables --------------------------------------------------------------
    const partOf = (table, tag) => [...table.children].find((child) => child.localName === tag) ?? null;
    const partsOf = (tag) => ({
        get() { return partOf(this, tag); },
        set(part) {
            partOf(this, tag)?.remove();
            if (part) placePart(this, tag, part);
        },
        configurable: true,
    });
    const placePart = (table, tag, part) => {
        const after = tag === "caption" ? [] : tag === "thead" ? ["caption", "colgroup"] : ["caption", "colgroup", "thead", "tbody", "tfoot"];
        table.insertBefore(part, [...table.children].find((child) => !after.includes(child.localName)) ?? null);
        return part;
    };
    const madePart = (table, tag) => partOf(table, tag) ?? placePart(table, tag, document.createElement(tag));
    if (protoOf("HTMLTableElement")) {
        for (const [member, tag] of [["caption", "caption"], ["tHead", "thead"], ["tFoot", "tfoot"]]) Object.defineProperty(protoOf("HTMLTableElement"), member, partsOf(tag));
    }
    const rowAt = (list, index, name) => {
        if (index < -1 || index > list.length) throw new DOMException(`There is no ${name} ${index}`, "IndexSizeError");
        return index === -1 ? list.at(-1) ?? null : list[index] ?? null;
    };
    const childrenOf = (element, tag) => [...element.children].filter((child) => child.localName === tag);
    /** The rows of the head come first and those of the foot last, wherever they are. */
    membersFor("HTMLTableElement", {
        get rows() {
            const parts = [...this.children];
            const within = (tag) => parts.filter((part) => part.localName === tag).flatMap((part) => childrenOf(part, "tr"));
            const middle = parts.flatMap((part) => (part.localName === "tr" ? [part] : part.localName === "tbody" ? childrenOf(part, "tr") : []));
            return [...within("thead"), ...middle, ...within("tfoot")];
        },
        get tBodies() { return childrenOf(this, "tbody"); },
        createCaption() { return madePart(this, "caption"); },
        createTHead() { return madePart(this, "thead"); },
        createTFoot() { return madePart(this, "tfoot"); },
        createTBody() {
            const body = document.createElement("tbody");
            this.insertBefore(body, [...this.children].findLast((child) => child.localName === "tbody")?.nextSibling ?? null);
            return body;
        },
        deleteCaption() { this.caption?.remove(); },
        deleteTHead() { this.tHead?.remove(); },
        deleteTFoot() { this.tFoot?.remove(); },
        insertRow(index = -1) {
            const rows = [...this.rows];
            const beside = rowAt(rows, index, "row");
            const row = document.createElement("tr");
            if (!beside) (this.tBodies[this.tBodies.length - 1] ?? this.createTBody()).append(row);
            else if (index === -1 || index === rows.length) (beside ?? rows.at(-1)).after(row);
            else beside.before(row);
            return row;
        },
        deleteRow(index) { rowAt([...this.rows], index, "row")?.remove(); },
    });
    membersFor("HTMLTableSectionElement", {
        get rows() { return childrenOf(this, "tr"); },
        insertRow(index = -1) {
            const beside = rowAt([...this.rows], index, "row");
            const row = document.createElement("tr");
            this.insertBefore(row, index === -1 ? null : beside);
            return row;
        },
        deleteRow(index) { rowAt([...this.rows], index, "row")?.remove(); },
    });
    membersFor("HTMLTableRowElement", {
        get cells() { return [...this.children].filter(({ localName }) => localName === "td" || localName === "th"); },
        get rowIndex() { return [...(this.closest("table")?.rows ?? [])].indexOf(this); },
        get sectionRowIndex() { return [...(this.parentNode?.rows ?? [])].indexOf(this); },
        insertCell(index = -1) {
            const beside = rowAt([...this.cells], index, "cell");
            const cell = document.createElement("td");
            this.insertBefore(cell, index === -1 ? null : beside);
            return cell;
        },
        deleteCell(index) { rowAt([...this.cells], index, "cell")?.remove(); },
    });
    membersFor("HTMLTableCellElement", { get cellIndex() { return [...(this.parentNode?.cells ?? [])].indexOf(this); } });

    // --- Names of handlers, which pages look for ------------------------------
    const HANDLERS = "abort animationcancel animationend animationiteration animationstart auxclick beforeinput beforematch beforetoggle blur cancel canplay " +
        "canplaythrough change click close command contextlost contextmenu contextrestored copy cuechange cut dblclick drag dragend dragenter dragleave " +
        "dragover dragstart drop durationchange emptied ended error focus formdata gotpointercapture input invalid keydown keypress keyup load loadeddata " +
        "loadedmetadata loadstart lostpointercapture mousedown mouseenter mouseleave mousemove mouseout mouseover mouseup paste pause play playing " +
        "pointercancel pointerdown pointerenter pointerleave pointermove pointerout pointerover pointerup progress ratechange reset resize scroll scrollend " +
        "securitypolicyviolation seeked seeking select selectionchange selectstart slotchange stalled submit suspend timeupdate toggle transitioncancel " +
        "transitionend transitionrun transitionstart volumechange waiting wheel";
    const PAGE_HANDLERS = "readystatechange visibilitychange fullscreenchange fullscreenerror pointerlockchange pointerlockerror";
    const WINDOW_HANDLERS = "afterprint beforeprint beforeunload hashchange languagechange message messageerror offline online pagehide pageshow popstate " +
        "rejectionhandled storage unhandledrejection unload";
    const nameHandlers = (thing, names) => {
        for (const name of names.split(" ")) if (!(`on${name}` in thing)) Object.defineProperty(thing, `on${name}`, { value: null, writable: true, configurable: true });
    };
    nameHandlers(protoOf("HTMLElement"), HANDLERS);
    nameHandlers(protoOf("SVGElement"), HANDLERS);
    nameHandlers(elementProto, "fullscreenchange fullscreenerror");
    nameHandlers(documentProto, `${HANDLERS} ${PAGE_HANDLERS}`);
    nameHandlers(globalThis, `${HANDLERS} ${WINDOW_HANDLERS}`);

    // --- What things call themselves ------------------------------------------
    const LANGUAGE = /^(Object|Function|Array|Number|Boolean|String|Date|RegExp|Proxy|\w*Error)$/;
    for (const [name, { value }] of Object.entries(Object.getOwnPropertyDescriptors(globalThis))) {
        if (typeof value !== "function" || !/^[A-Z]/.test(name) || LANGUAGE.test(name)) continue;
        const { prototype } = value;
        // The engine's lists of nodes are arrays.
        if (typeof prototype !== "object" || !prototype || prototype === Array.prototype || Object.hasOwn(prototype, Symbol.toStringTag)) continue;
        Object.defineProperty(prototype, Symbol.toStringTag, { value: name, configurable: true });
    }
    for (const [thing, name] of [
        [navigator, "Navigator"], [history, "History"], [screen, "Screen"], [performance, "Performance"], [customElements, "CustomElementRegistry"],
        [visualViewport, "VisualViewport"],
    ]) {
        if (!thing || Object.getPrototypeOf(thing) !== Object.prototype) continue;
        if (missing(name)) add(name, { [name]: class { constructor() { throw new TypeError("Illegal constructor"); } } }[name]);
        Object.defineProperty(protoOf(name), Symbol.toStringTag, { value: name, configurable: true });
        Object.setPrototypeOf(thing, protoOf(name));
    }
    if (!(Symbol.toStringTag in globalThis)) Object.defineProperty(globalThis, Symbol.toStringTag, { value: "Window", configurable: true });
    }

