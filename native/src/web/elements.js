    // --- Kinds of elements ---------------------------------------------------
    // The engine gives all elements one prototype, so these go by name.
    const interfaces = {
        Anchor: "a", Area: "area", Audio: "audio", Base: "base", Body: "body", BR: "br", Button: "button", Canvas: "canvas",
        Dialog: "dialog", Details: "details", Div: "div", DList: "dl", FieldSet: "fieldset", Form: "form", Head: "head",
        Heading: "h1 h2 h3 h4 h5 h6", HR: "hr", Html: "html", IFrame: "iframe", Image: "img", Input: "input", Label: "label",
        LI: "li", Link: "link", Media: "audio video", Meta: "meta", OList: "ol", Option: "option", Paragraph: "p",
        Picture: "picture", Pre: "pre", Progress: "progress", Script: "script", Select: "select", Slot: "slot",
        Source: "source", Span: "span", Style: "style", Table: "table", TableCell: "td th", TableRow: "tr",
        TableSection: "tbody thead tfoot", Template: "template", TextArea: "textarea", Title: "title", UList: "ul", Video: "video",
    };
    const makeInterface = (name, proto, test) => {
        const made = { [name]: function () { throw new TypeError("Illegal constructor"); } }[name];
        made.prototype = proto;
        Object.defineProperty(made, Symbol.hasInstance, { value: (thing) => Boolean(thing && typeof thing === "object" && test(thing)) });
        add(name, made);
    };
    for (const [name, tags] of Object.entries(interfaces)) {
        const list = tags.split(" ");
        makeInterface(`HTML${name}Element`, elementProto, (thing) => list.includes(thing.localName));
    }
    makeInterface("SVGElement", elementProto, (thing) => thing.namespaceURI === "http://www.w3.org/2000/svg");
    // The engine has none of these, but pages ask whether things are one.
    for (const name of ["DocumentType", "ProcessingInstruction", "Attr", "NamedNodeMap", "DOMTokenList", "HTMLObjectElement", "HTMLEmbedElement", "HTMLMapElement"]) {
        if (missing(name)) makeInterface(name, {}, () => false);
    }
    for (const name of ["SVGSVGElement", "SVGGraphicsElement"]) makeInterface(name, elementProto, (thing) => thing instanceof SVGElement);
    makeInterface("CharacterData", nodeProto, (thing) => [3, 4, 8].includes(thing.nodeType));
    makeInterface("DocumentFragment", nodeProto, (thing) => thing.nodeType === 11);
    makeInterface("NodeList", Array.prototype, Array.isArray);
    makeInterface("HTMLCollection", Array.prototype, Array.isArray);
    extend(Array.prototype, {
        item(index) { return this[index] ?? null; },
    });
    for (const [name, type] of [["Text", 3], ["Comment", 8]]) {
        const make = name === "Text" ? "createTextNode" : "createComment";
        const made = { [name]: function (text = "") { return document[make](text); } }[name];
        made.prototype = nodeProto;
        Object.defineProperty(made, Symbol.hasInstance, { value: (thing) => thing?.nodeType === type });
        add(name, made);
    }

    // --- Attributes as properties --------------------------------------------
    hasBaseElement = hasBaseElement || Boolean((document.head ?? document).querySelector("base[href]") || document.querySelector("base[href]"));
    const resolveWith = (address, base) => {
        try { return new URL(address, base).href; } catch { return address; }
    };
    const resolve = (address) => resolveWith(address, hasBaseElement ? document.baseURI : here.href);
    const mirror = (property, { attribute = property.toLowerCase(), read, write = String } = {}) => extend(elementProto, {
        get [property]() { return read ? read(this.getAttribute(attribute), this) : this.getAttribute(attribute) ?? ""; },
        set [property](value) {
            value = write(value);
            if (value === false) this.removeAttribute(attribute);
            else this.setAttribute(attribute, value === true ? "" : value);
        },
    });
    for (const name of [
        "name", "alt", "rel", "target", "title", "lang", "dir", "media", "charset", "placeholder", "accept", "autocomplete", "min", "max",
        "step", "pattern", "sizes", "srcset", "srcdoc", "integrity", "loading", "decoding", "role", "slot", "scope", "wrap", "kind",
        "label", "srclang", "accessKey", "enctype", "nonce", "as", "referrerPolicy", "autocapitalize", "inputMode", "download", "allow",
    ]) mirror(name);
    mirror("htmlFor", { attribute: "for" });
    mirror("httpEquiv", { attribute: "http-equiv" });
    mirror("crossOrigin", { read: (value) => value });
    mirror("contentEditable", { read: (value) => (value === "" ? "true" : value ?? "inherit") });
    mirror("defaultValue", { attribute: "value" });
    for (const name of [
        "required", "readOnly", "multiple", "autofocus", "async", "defer", "noModule", "open", "inert", "controls", "autoplay", "loop",
        "muted", "playsInline", "noValidate", "reversed",
    ]) mirror(name, { read: (value) => value !== null, write: Boolean });
    mirror("draggable", { read: (value) => value === "true" });
    mirror("spellcheck", { read: (value) => value !== "false" });
    for (const [name, missingValue] of [["maxLength", -1], ["minLength", -1], ["size", 20], ["colSpan", 1], ["rowSpan", 1], ["rows", 2], ["cols", 20]]) {
        mirror(name, { read: (value) => (value === null ? missingValue : parseInt(value, 10)) });
    }
    mirror("tabIndex", { read: (value, element) =>
        (value === null ? (/^(a|button|input|select|textarea)$/.test(element.localName) ? 0 : -1) : parseInt(value, 10)) });
    for (const name of ["src", "poster", "cite"]) {
        // The engine can't open `blob:` addresses, so those turn into their content.
        mirror(name, { read: (value) => (value ? resolve(value) : ""), write: (value) => blobContent(String(value)) });
    }
    mirror("action", { read: (value) => resolve(value ?? "") });
    mirror("method", { read: (value) => (value?.toLowerCase() === "post" ? "post" : "get") });
    for (const name of ["label", "hidden", "expanded", "checked", "selected", "disabled", "current", "live", "controls", "modal", "pressed", "valueNow"]) {
        mirror(`aria${name[0].toUpperCase()}${name.slice(1)}`, { attribute: `aria-${name.toLowerCase()}`, read: (value) => value });
    }

    // --- Elements and their neighbours ---------------------------------------
    const parse = (html, around) => {
        const holder = document.createElement(around && !/^(html|template|#.*)$/.test(around.localName) ? around.localName : "div");
        holder.innerHTML = html;
        return [...holder.childNodes];
    };
    const put = (element, where, nodes) => {
        const places = {
            beforebegin: [element.parentNode, element], afterbegin: [element, element.firstChild],
            beforeend: [element, null], afterend: [element.parentNode, element.nextSibling],
        };
        const place = places[String(where).toLowerCase()];
        if (!place) throw new DOMException(`${where} is not a place`, "SyntaxError");
        if (place[0]) for (const node of nodes) place[0].insertBefore(node, place[1]);
    };
    const trail = (node) => {
        const list = [];
        for (; node; node = node.parentNode) list.unshift(node);
        return list;
    };
    extend(nodeProto, {
        isSameNode(other) { return this === other; },
        isEqualNode(other) { return this === other || (this.nodeType === other?.nodeType && (this.outerHTML ?? this.textContent) === (other.outerHTML ?? other.textContent)); },
        normalize() {
            for (let node = this.firstChild; node;) {
                const next = node.nextSibling;
                if (node.nodeType !== 3) node.normalize();
                else if (!node.textContent) node.remove();
                else if (next?.nodeType === 3) {
                    node.textContent += next.textContent;
                    next.remove();
                    continue;
                }
                node = next;
            }
        },
        compareDocumentPosition(other) {
            if (this === other) return 0;
            const [mine, its] = [trail(this), trail(other)];
            if (mine[0] !== its[0]) return 1 | 32 | 2;
            let depth = 0;
            while (mine[depth] === its[depth]) depth++;
            if (depth === mine.length) return 16 | 4;
            if (depth === its.length) return 8 | 2;
            const siblings = [...mine[depth - 1].childNodes];
            return siblings.indexOf(mine[depth]) < siblings.indexOf(its[depth]) ? 4 : 2;
        },
        get baseURI() {
            if (!hasBaseElement) return here.href;
            const base = (document.head?.querySelector("base[href]") ?? document.querySelector("base[href]"))?.getAttribute("href");
            return base ? new URL(base, here.href).href : here.href;
        },
    });
    extend(elementProto, {
        insertAdjacentHTML(where, html) { put(this, where, parse(html, /^(before|after)(begin|end)$/.test(where) && this)); wire(this.parentNode ?? this); },
        insertAdjacentElement(where, element) { put(this, where, [element]); return element; },
        insertAdjacentText(where, text) { put(this, where, [document.createTextNode(text)]); },
        toggleAttribute(name, force = !this.hasAttribute(name)) {
            if (force) this.setAttribute(name, "");
            else this.removeAttribute(name);
            return force;
        },
        getAttributeNS(_, name) { return this.getAttribute(name); },
        setAttributeNS(_, name, value) { this.setAttribute(name, value); },
        removeAttributeNS(_, name) { this.removeAttribute(name); },
        hasAttributeNS(_, name) { return this.hasAttribute(name); },
        checkVisibility() { return this.isConnected && this.getClientRects().length > 0; },
        setPointerCapture() {},
        releasePointerCapture() {},
        hasPointerCapture() { return false; },
        get text() { return this.textContent; },
        set text(value) { this.textContent = value; },
        get part() { return this.getAttribute("part") ?? ""; },
        select() { this.focus(); },
        show() { this.open = true; },
        showModal() { this.open = true; },
        close(value) {
            this.open = false;
            if (value !== undefined) this.returnValue = value;
            this.dispatchEvent(new Event("close"));
        },
    });
    // The engine puts the insides of templates in the wrong place.
    const innerHTML = Object.getOwnPropertyDescriptor(elementProto, "innerHTML");
    Object.defineProperty(elementProto, "innerHTML", { ...innerHTML,
        get() { return innerHTML.get.call(this.localName === "template" ? this.content : this); },
        set(html) {
            html = html === null ? "" : String(html);
            if (this.localName === "template") this.content.replaceChildren(...parse(html));
            else innerHTML.set.call(this, html);
            if (/<base\b/i.test(html)) hasBaseElement = true;
            if (/\son[a-z]+\s*=/i.test(html)) wire(this);
            if (/<select/i.test(html)) showChosen(this);
        },
    });

    // --- Handlers written in the page, such as onclick="..." -----------------
    const handlers = [
        "click", "dblclick", "mousedown", "mouseup", "mousemove", "mouseover", "mouseout", "mouseenter", "mouseleave", "keydown", "keyup",
        "keypress", "input", "change", "submit", "reset", "focus", "blur", "load", "error", "scroll", "wheel", "touchstart", "touchend",
        "pointerdown", "pointerup", "pointermove", "contextmenu", "toggle",
    ];
    const wiring = handlers.map((name) => `[on${name}]`).join(",");
    const wireOne = (element, name) => {
        const code = element.getAttribute(name);
        // The engine takes care of <body onload>.
        if (element.localName === "body" && name === "onload") return;
        if (code === null) {
            element[name] = null;
            return;
        }
        let written = null;
        element[name] = function (event) {
            written ??= new Function("event", code);
            const result = written.call(this, event);
            if (result === false) event.preventDefault();
            return result;
        };
    };
    const wire = (root) => {
        for (const element of root?.querySelectorAll?.(wiring) ?? []) {
            for (const name of handlers) if (element.hasAttribute(`on${name}`)) wireOne(element, `on${name}`);
        }
    };
    wire(document);

    // --- Scripts that scripts add --------------------------------------------
    const ran = new WeakSet(document.querySelectorAll("script"));
    let current = null;
    const fire = (element, type) => element.dispatchEvent(new Event(type));
    const runScript = (script) => {
        const type = (script.getAttribute("type") ?? "").trim().toLowerCase();
        const isModule = type === "module";
        if (ran.has(script) || !(isModule || /^(|(text|application)\/(x-)?(java|ecma)script)$/.test(type))) return;
        const { src } = script;
        const code = script.textContent;
        if (!src && !code) return;
        ran.add(script);
        if (script.noModule) return;
        if (isModule) {
            const address = src || `data:text/javascript,${encodeURIComponent(code)}`;
            import(address).then(() => fire(script, "load"), () => fire(script, "error"));
        } else if (src.startsWith("data:")) {
            fetch(src).then((reply) => reply.text()).then((text) => {
                (0, eval)(text);
                fire(script, "load");
            });
        } else if (src) {
            request("script", { url: src }, (answer) => {
                current = answer.starts ? script : null;
                if (!answer.starts) fire(script, answer.ran ? "load" : "error");
                return answer.starts;
            });
        } else {
            current = script;
            try {
                (0, eval)(code);
            } catch (error) {
                later(() => { throw error; });
            } finally {
                current = null;
            }
        }
    };
    const runScriptsIn = (nodes) => {
        for (const node of nodes) {
            if (node?.nodeType !== 1 || !node.isConnected) continue;
            if (node.localName === "script") runScript(node);
            else if (node.firstElementChild) for (const script of node.querySelectorAll("script")) runScript(script);
        }
    };
    for (const name of ["appendChild", "insertBefore", "replaceChild", "append", "prepend", "replaceChildren", "before", "after", "replaceWith"]) {
        for (const proto of new Set([nodeProto, elementProto, documentProto])) {
            const own = Object.getOwnPropertyDescriptor(proto, name);
            if (typeof own?.value !== "function") continue;
            // The most used ones take one new node, which is rarely a script or has one inside.
            const one = ["appendChild", "insertBefore"].includes(name);
            Object.defineProperty(proto, name, { ...own, value: one ? function (node, next) {
                const isFrag = node?.nodeType === 11;
                const added = isFrag && node.querySelector?.("script") ? [...node.childNodes] : null;
                const result = name === "appendChild" ? own.value.call(this, node) : own.value.call(this, node, next);
                if (added) runScriptsIn(added);
                else if (!isFrag && (node.firstElementChild || node.localName === "script")) runScriptsIn([node]);
                return result;
            } : function (...nodes) {
                // A fragment is empty afterwards, so this has to come first.
                const added = nodes.flatMap((node) => (node?.nodeType === 11 ? (node.querySelector?.("script") ? [...node.childNodes] : []) : [node]));
                const result = own.value.apply(this, nodes);
                if (added.length) runScriptsIn(added);
                return result;
            } });
        }
    }

    // --- Pictures and styles that have arrived -------------------------------
    const sizes = new Map();
    const loose = new Set();
    let news = [];
    const addressOf = (element) => resolve(element.getAttribute(element.localName === "link" ? "href" : "src") ?? "");
    // Pictures that ask other sites for permission are loaded on their own.
    const asksFor = (element) => element.localName === "img" && element.hasAttribute("crossorigin");
    const newsOf = (element, all) => {
        const address = addressOf(element);
        return (asksFor(element) && all.get(`asks ${address}`)) || (asksFor(element) && !element.isConnected ? undefined : all.get(address));
    };
    const showNews = () => {
        const fresh = new Map(news.splice(0).map((message) => [message.arrived, message]));
        if (!fresh.size) return;
        const base = document.baseURI;
        const resolved = new Map();
        const urlOf = (raw) => {
            let hit = resolved.get(raw);
            if (hit === undefined) {
                hit = resolveWith(raw, base);
                resolved.set(raw, hit);
            }
            return hit;
        };
        for (const element of new Set([...document.querySelectorAll("img[src],link[rel~=stylesheet]"), ...loose])) {
            const raw = element.getAttribute(element.localName === "link" ? "href" : "src") ?? "";
            const address = raw ? urlOf(raw) : base;
            const asks = asksFor(element);
            const message = (asks && fresh.get(`asks ${address}`)) || (asks && !element.isConnected ? undefined : fresh.get(address));
            if (!message) continue;
            loose.delete(element);
            fire(element, message.ok ? "load" : "error");
        }
    };
    arrived = (message) => {
        sizes.set(message.arrived, message);
        news.push(message);
        if (news.length === 1) later(showNews);
    };
    noticed = (element, key) => {
        if (key.startsWith("on")) wireOne(element, key);
        else if (key === "src" && element.localName === "img") {
            const known = sizeOf(element);
            if (known) later(() => fire(element, known.ok ? "load" : "error"));
            else if (!element.isConnected && /^(https?|data):/.test(element.src)) {
                // The engine only loads pictures that are on the page.
                loose.add(element);
                tell("picture", { url: element.src, asks: asksFor(element) });
            }
        }
    };
    const sizeOf = (element) => newsOf(element, sizes);
    extend(elementProto, {
        get complete() { return !this.getAttribute("src") || Boolean(sizeOf(this)); },
        get naturalWidth() { return sizeOf(this)?.width ?? 0; },
        get naturalHeight() { return sizeOf(this)?.height ?? 0; },
        get currentSrc() { return this.src; },
        decode() {
            if (this.complete) return Promise.resolve();
            return new Promise((done, failed) => {
                this.addEventListener("load", () => done(), { once: true });
                this.addEventListener("error", () => failed(new DOMException("The picture is broken", "EncodingError")), { once: true });
            });
        },
    });
    const Image = function (width, height) {
        const image = document.createElement("img");
        if (width !== undefined) image.setAttribute("width", width);
        if (height !== undefined) image.setAttribute("height", height);
        return image;
    };
    Image.prototype = elementProto;
    add("Image", Image);
    // Pages switch these on once they've loaded, which the engine doesn't do.
    for (const link of (document.head ?? document).querySelectorAll("link[rel=preload][onload]")) later(() => fire(link, "load"));

    // --- Forms ---------------------------------------------------------------
    const controls = (form) => {
        const all = [...form.querySelectorAll("input,select,textarea,button")];
        return form.id ? [...all, ...document.querySelectorAll(`[form="${CSS.escape(form.id)}"]`)] : all;
    };
    const entries = (form, submitter) => controls(form).flatMap((control) => {
        const name = control.getAttribute("name");
        const type = control.localName === "button" ? control.type || "submit" : control.type;
        if (!name || control.hasAttribute("disabled") || type === "file") return [];
        if (["submit", "button", "reset", "image"].includes(type) && control !== submitter) return [];
        if (["checkbox", "radio"].includes(type)) return control.checked ? [[name, control.getAttribute("value") ?? "on"]] : [];
        return [[name, control.value ?? ""]];
    });
    const sendForm = (form, submitter) => {
        const pairs = new URLSearchParams(entries(form, submitter)).toString();
        const url = new URL(submitter?.getAttribute("formaction") ?? form.getAttribute("action") ?? "", location.href);
        const beside = form.target === "_blank";
        if (form.method === "post") {
            tell("open", { url: url.href, beside, form: pairs });
        } else {
            url.search = pairs;
            tell("open", { url: url.href, beside });
        }
    };
    extend(elementProto, {
        get form() { return this.getAttribute("form") ? document.getElementById(this.getAttribute("form")) : this.closest("form"); },
        get elements() {
            const list = controls(this);
            for (const control of list) {
                for (const name of [control.getAttribute("name"), control.id]) if (name && !(name in list)) list[name] = control;
            }
            return list;
        },
        submit() { sendForm(this); },
        requestSubmit(submitter = null) {
            const event = new SubmitEvent("submit", { bubbles: true, cancelable: true, submitter });
            if (this.dispatchEvent(event)) sendForm(this, submitter);
        },
        reset() {
            for (const control of controls(this)) {
                if (["checkbox", "radio"].includes(control.type)) control.checked = control.hasAttribute("checked");
                else if (/^(input|textarea)$/.test(control.localName)) control.value = control.getAttribute("value") ?? "";
            }
            this.dispatchEvent(new Event("reset", { bubbles: true }));
        },
        get validity() {
            const empty = this.required && !this.value;
            return { valid: !empty, valueMissing: empty, customError: false, typeMismatch: false, patternMismatch: false };
        },
        get willValidate() { return true; },
        get validationMessage() { return this.validity.valid ? "" : "Please fill in this field."; },
        checkValidity() {
            const all = this.localName === "form" ? controls(this) : [this];
            const wrong = all.filter((control) => !control.validity.valid);
            for (const control of wrong) control.dispatchEvent(new Event("invalid", { cancelable: true }));
            return wrong.length === 0;
        },
        reportValidity() { return this.checkValidity(); },
        setCustomValidity() {},
        get labels() { return this.id ? [...document.querySelectorAll(`label[for="${CSS.escape(this.id)}"]`)] : []; },
        get files() { return null; },
    });

    // --- Drop-down lists -----------------------------------------------------
    // The engine doesn't have them. `page.css` shows one option, or all of them
    // while the list is open.
    const CHOSEN = "crust-chosen";
    const optionsOf = (list) => [...list.querySelectorAll("option")];
    const listOf = (option) => option.closest("select");
    const nameOf = (option) => option.getAttribute("value") ?? option.textContent.trim();
    const chosenIn = (list) => {
        const options = optionsOf(list);
        const marked = options.filter((option) => option.hasAttribute(CHOSEN));
        if (marked.length || list.hasAttribute("multiple")) return marked;
        const first = options.findLast((option) => option.hasAttribute("selected")) ?? options.find((option) => !option.disabled);
        return first ? [first] : [];
    };
    const choose = (list, wanted) => {
        for (const option of optionsOf(list)) {
            if (wanted.includes(option) !== option.hasAttribute(CHOSEN)) option.toggleAttribute(CHOSEN);
        }
    };
    const showChosen = (root) => {
        for (const list of root.querySelectorAll("select")) choose(list, chosenIn(list));
    };
    showChosen(document);
    const value = Object.getOwnPropertyDescriptor(elementProto, "value");
    Object.defineProperty(elementProto, "value", { ...value,
        get() {
            if (this.localName === "select") return chosenIn(this).map(nameOf)[0] ?? "";
            return this.localName === "option" ? nameOf(this) : value.get.call(this);
        },
        set(wanted) {
            if (this.localName === "select") choose(this, optionsOf(this).filter((option) => nameOf(option) === String(wanted)).slice(0, 1));
            else value.set.call(this, wanted);
        },
    });
    extend(elementProto, {
        get options() { return this.localName === "select" ? optionsOf(this) : undefined; },
        get selectedOptions() { return chosenIn(this); },
        get selectedIndex() { return this.localName === "select" ? optionsOf(this).indexOf(chosenIn(this)[0]) : -1; },
        set selectedIndex(index) { choose(this, [optionsOf(this)[index]]); },
        get index() { return optionsOf(listOf(this)).indexOf(this); },
        get selected() { return Boolean(listOf(this) && chosenIn(listOf(this)).includes(this)); },
        set selected(wanted) {
            const list = listOf(this);
            if (!list) this.toggleAttribute("selected", Boolean(wanted));
            else if (wanted && !list.hasAttribute("multiple")) choose(list, [this]);
            else this.toggleAttribute(CHOSEN, Boolean(wanted));
        },
        add(option, before = null) { this.insertBefore(option, typeof before === "number" ? optionsOf(this)[before] ?? null : before); },
    });
    add("Option", function (text = "", name, _, selected) {
        const option = document.createElement("option");
        option.textContent = text;
        if (name !== undefined) option.setAttribute("value", name);
        if (selected) option.setAttribute("selected", "");
        return option;
    });
    globalThis.addEventListener("click", ({ target }) => {
        const list = target?.closest?.("select");
        for (const open of document.querySelectorAll("select[crust-open]")) if (open !== list) open.removeAttribute("crust-open");
        if (!list || list.disabled || list.hasAttribute("multiple")) return;
        const option = target.closest("option");
        if (list.hasAttribute("crust-open") && option && !option.disabled && !option.selected) {
            choose(list, [option]);
            for (const type of ["input", "change"]) list.dispatchEvent(new Event(type, { bubbles: true }));
        }
        list.toggleAttribute("crust-open");
    });

    // --- Walking through a page ----------------------------------------------
    const NodeFilter = { FILTER_ACCEPT: 1, FILTER_REJECT: 2, FILTER_SKIP: 3, SHOW_ALL: 0xffffffff, SHOW_ELEMENT: 1, SHOW_TEXT: 4, SHOW_COMMENT: 128 };
    class TreeWalker {
        constructor(root, whatToShow = NodeFilter.SHOW_ALL, filter = null) { Object.assign(this, { root, whatToShow, filter, currentNode: root }); }
        #judge(node) {
            if (!((1 << (node.nodeType - 1)) & this.whatToShow)) return NodeFilter.FILTER_SKIP;
            const { filter } = this;
            return filter ? (typeof filter === "function" ? filter(node) : filter.acceptNode(node)) : NodeFilter.FILTER_ACCEPT;
        }
        #inside(first, next) {
            for (let node = this.currentNode[first]; node;) {
                const verdict = this.#judge(node);
                if (verdict === NodeFilter.FILTER_ACCEPT) return (this.currentNode = node);
                if (verdict === NodeFilter.FILTER_SKIP && node[first]) {
                    node = node[first];
                    continue;
                }
                while (node && !node[next]) node = node.parentNode === this.currentNode ? null : node.parentNode;
                node = node?.[next];
            }
            return null;
        }
        firstChild() { return this.#inside("firstChild", "nextSibling"); }
        lastChild() { return this.#inside("lastChild", "previousSibling"); }
        #beside(next) {
            for (let node = this.currentNode[next]; node; node = node[next]) {
                if (this.#judge(node) === NodeFilter.FILTER_ACCEPT) return (this.currentNode = node);
            }
            return null;
        }
        nextSibling() { return this.#beside("nextSibling"); }
        previousSibling() { return this.#beside("previousSibling"); }
        parentNode() {
            for (let node = this.currentNode; node && node !== this.root;) {
                node = node.parentNode;
                if (node && this.#judge(node) === NodeFilter.FILTER_ACCEPT) return (this.currentNode = node);
            }
            return null;
        }
        nextNode() {
            let node = this.currentNode;
            let verdict = NodeFilter.FILTER_ACCEPT;
            while (true) {
                if (verdict !== NodeFilter.FILTER_REJECT && node.firstChild) node = node.firstChild;
                else {
                    while (node && node !== this.root && !node.nextSibling) node = node.parentNode;
                    if (!node || node === this.root) return null;
                    node = node.nextSibling;
                }
                verdict = this.#judge(node);
                if (verdict === NodeFilter.FILTER_ACCEPT) return (this.currentNode = node);
            }
        }
        previousNode() {
            let node = this.currentNode;
            while (node && node !== this.root) {
                if (node.previousSibling) {
                    node = node.previousSibling;
                    while (node.lastChild && this.#judge(node) !== NodeFilter.FILTER_REJECT) node = node.lastChild;
                } else {
                    node = node.parentNode;
                }
                if (node && this.#judge(node) === NodeFilter.FILTER_ACCEPT) return (this.currentNode = node);
            }
            return null;
        }
    }
    add("NodeFilter", NodeFilter);
    add("TreeWalker", TreeWalker);
    extend(documentProto, {
        createTreeWalker: (root, show, filter) => new TreeWalker(root, show, filter),
        createNodeIterator(root, show, filter) {
            const walker = new TreeWalker(root, show, filter);
            return { root, nextNode: () => walker.nextNode(), previousNode: () => walker.previousNode(), detach() {} };
        },
        createRange: () => new Range(),
        importNode: (node, deep) => node.cloneNode(deep),
        adoptNode(node) { node.remove?.(); return node; },
        getElementsByName: (name) => [...document.querySelectorAll(`[name="${CSS.escape(String(name))}"]`)],
    });
    class Range {
        startContainer = document;
        startOffset = 0;
        endContainer = document;
        endOffset = 0;
        get collapsed() { return this.startContainer === this.endContainer && this.startOffset === this.endOffset; }
        get commonAncestorContainer() {
            const ends = trail(this.endContainer);
            return trail(this.startContainer).filter((node, index) => node === ends[index]).at(-1);
        }
        setStart(node, offset) { [this.startContainer, this.startOffset] = [node, offset]; }
        setEnd(node, offset) { [this.endContainer, this.endOffset] = [node, offset]; }
        selectNodeContents(node) {
            this.setStart(node, 0);
            this.setEnd(node, node.childNodes.length || node.textContent.length);
        }
        selectNode(node) {
            const at = [...node.parentNode.childNodes].indexOf(node);
            this.setStart(node.parentNode, at);
            this.setEnd(node.parentNode, at + 1);
        }
        collapse(toStart) {
            if (toStart) this.setEnd(this.startContainer, this.startOffset);
            else this.setStart(this.endContainer, this.endOffset);
        }
        cloneRange() { return Object.assign(new Range(), this); }
        createContextualFragment(html) {
            const fragment = document.createDocumentFragment();
            fragment.append(...parse(html));
            return fragment;
        }
        #box() { return this.startContainer.nodeType === 1 ? this.startContainer : this.startContainer.parentElement ?? document.documentElement; }
        getBoundingClientRect() { return this.#box().getBoundingClientRect(); }
        getClientRects() { return this.#box().getClientRects(); }
        detach() {}
    }
    add("Range", Range);

    // --- Pages made from text ------------------------------------------------
    const makeDocument = (html) => {
        const root = document.createElement("html");
        const [head, body] = [document.createElement("head"), document.createElement("body")];
        root.append(head, body);
        body.innerHTML = html;
        for (const node of body.querySelectorAll("title,meta,link[rel]")) head.append(node);
        const page = Object.create(documentProto);
        const members = { documentElement: root, head, body, defaultView: null, readyState: "complete", nodeType: 9, childNodes: [root], firstChild: root, children: [root] };
        for (const [name, value] of Object.entries(members)) Object.defineProperty(page, name, { value });
        Object.defineProperty(page, "title", { get: () => root.querySelector("title")?.textContent ?? "" });
        for (const name of ["querySelector", "querySelectorAll", "getElementsByTagName", "getElementsByClassName"]) {
            Object.defineProperty(page, name, { value: (wanted) => root[name](wanted) });
        }
        Object.defineProperty(page, "getElementById", { value: (id) => root.querySelector(`#${CSS.escape(id)}`) });
        for (const name of ["createElement", "createElementNS", "createTextNode", "createComment", "createDocumentFragment"]) {
            Object.defineProperty(page, name, { value: (...values) => document[name](...values) });
        }
        return page;
    };
    add("DOMParser", class DOMParser { parseFromString(text) { return makeDocument(String(text)); } });
    add("XMLSerializer", class XMLSerializer { serializeToString(node) { return (node.documentElement ?? node).outerHTML ?? node.textContent; } });

    // --- Sizes of elements (kept here so canvas.js can load lazily) ---
    const elementSizeIn = (element, name, normal) => {
        const digits = /^[ \t\n\f\r]*\+?(\d+)/.exec(element.getAttribute(name) ?? "");
        return digits ? Math.max(0, Math.min(Math.trunc(Number(digits[1])) || 0, 2 ** 31 - 1)) : normal;
    };
    for (const [name, normal] of [["width", 300], ["height", 150]]) {
        const shown = name === "width" ? "offsetWidth" : "offsetHeight";
        const natural = name === "width" ? "naturalWidth" : "naturalHeight";
        Object.defineProperty(elementProto, name, {
            configurable: true,
            get() {
                switch (this.localName) {
                    case "canvas": return elementSizeIn(this, name, normal);
                    case "img": return (this.isConnected && this[shown]) || elementSizeIn(this, name, this[natural]);
                    case "video": case "source": return elementSizeIn(this, name, 0);
                    case "iframe": case "embed": case "object": case "table": case "td": case "th": case "col": case "hr": case "pre":
                        return this.getAttribute(name) ?? "";
                    default: return undefined;
                }
            },
            set(value) {
                if (/^(canvas|img|video|source)$/.test(this.localName)) {
                    // Numbers wrap around here, and the ones that are too large count as missing.
                    const size = Number(value) >>> 0;
                    this.setAttribute(name, String(size < 2 ** 31 ? size : this.localName === "canvas" ? normal : 0));
                }
                else if (/^(iframe|embed|object|table|td|th|col|hr|pre)$/.test(this.localName)) this.setAttribute(name, String(value));
                else Object.defineProperty(this, name, { value, writable: true, configurable: true, enumerable: true });
            },
        });
    }

