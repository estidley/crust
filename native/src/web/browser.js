    // --- Whether anybody can see the page --------------------------------------
    let isShown = true;
    const changeShown = (shown) => {
        isShown = shown;
        document.dispatchEvent(new Event("visibilitychange", { bubbles: true }));
    };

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
                tell("store", { items: Object.fromEntries(data) });
            });
        }));
        add("sessionStorage", storage({}, () => {}));
    }

    // --- Where the page is ---------------------------------------------------
    let here = new URL(location.href);
    const movedTo = (url, push) => {
        here = url;
        tell("moved", { url: url.href, push });
    };
    const sameButHash = (url) => url.href.split("#")[0] === here.href.split("#")[0];
    const showHash = () => {
        const name = decodeURIComponent(here.hash.slice(1));
        (document.getElementById(name) ?? document.getElementsByName(name)[0])?.scrollIntoView();
    };
    const go = (address, replace) => {
        const url = new URL(String(address), document.baseURI);
        if (url.hash && sameButHash(url)) {
            const oldURL = here.href;
            if (url.href === oldURL) return showHash();
            movedTo(url, !replace);
            showHash();
            later(() => globalThis.dispatchEvent(new HashChangeEvent("hashchange", { oldURL, newURL: url.href })));
        } else if (url.protocol !== "javascript:") {
            tell("open", { url: url.href, replace });
        }
    };
    const place = {
        assign: (url) => go(url, false),
        replace: (url) => go(url, true),
        reload: () => tell("step", { by: 0 }),
        toString: () => here.href,
        ancestorOrigins: [],
        get origin() { return here.origin; },
    };
    for (const part of ["href", "protocol", "host", "hostname", "port", "pathname", "search", "hash"]) {
        Object.defineProperty(place, part, { enumerable: true, get: () => here[part], set(value) {
            if (part === "href") return go(value, false);
            const next = new URL(here.href);
            next[part] = value;
            if (next.href !== here.href) go(next.href, false);
        } });
    }
    Object.defineProperty(globalThis, "location", { configurable: true, get: () => place, set: (url) => go(url, false) });

    let pageState = null;
    let steps = 1;
    const move = (push) => (value, _, address) => {
        const url = new URL(address === undefined || address === null ? here.href : String(address), document.baseURI);
        if (url.origin !== here.origin) throw new DOMException("That address belongs to another site", "SecurityError");
        pageState = structuredClone(value);
        if (push) steps++;
        movedTo(url, push);
    };
    add("history", {
        scrollRestoration: "auto",
        get length() { return steps; },
        get state() { return pageState; },
        pushState: move(true),
        replaceState: move(false),
        go: (by = 0) => tell("step", { by: Math.trunc(by) || 0 }),
        back: () => tell("step", { by: -1 }),
        forward: () => tell("step", { by: 1 }),
    });
    // The engine scrolls for links like "#top" without telling anyone.
    globalThis.addEventListener("click", (event) => {
        const link = event.defaultPrevented ? null : event.target?.closest?.("a[href]");
        if (!link || link.target) return;
        const url = new URL(link.getAttribute("href"), document.baseURI);
        if (url.hash && sameButHash(url)) go(url.href, false);
    });
    const refresh = (document.head ?? document).querySelector("meta[http-equiv=refresh i]")?.getAttribute("content");
    const [, seconds, target] = /^\s*([\d.]+)\s*(?:[;,]\s*(?:url\s*=\s*)?["']?([^"']*))?/i.exec(refresh ?? "") ?? [];
    if (seconds !== undefined) setTimeout(() => (target ? place.replace(target) : place.reload()), seconds * 1000);

    // --- The document --------------------------------------------------------
    let written = null;
    extend(documentProto, {
        get cookie() { return web && allowCookies ? ask("cookie") : ""; },
        set cookie(text) { if (web && allowCookies) ask("cookie", String(text)); },
        get location() { return place; },
        set location(url) { go(url, false); },
        get URL() { return here.href; },
        get documentURI() { return here.href; },
        get domain() { return here.hostname; },
        get referrer() { return ""; },
        get forms() { return [...document.querySelectorAll("form")]; },
        get images() { return [...document.querySelectorAll("img")]; },
        get links() { return [...document.querySelectorAll("a[href],area[href]")]; },
        get scripts() { return [...document.querySelectorAll("script")]; },
        get currentScript() {
            if (current || document.readyState !== "loading") return current;
            const address = ask("current");
            return address ? document.scripts.find((script) => script.src === address) ?? null : null;
        },
        get hidden() { return !isShown; },
        get visibilityState() { return isShown ? "visible" : "hidden"; },
        hasFocus: () => true,
        get characterSet() { return "UTF-8"; },
        get compatMode() { return "CSS1Compat"; },
        get contentType() { return "text/html"; },
        get dir() { return document.documentElement?.dir ?? ""; },
        get doctype() { return null; },
        get lastModified() { return new Date().toLocaleString("en-US"); },
        execCommand: () => false,
        queryCommandSupported: () => false,
        implementation: { createHTMLDocument: (title = "") => makeDocument(`<title>${title}</title>`), hasFeature: () => true },
        write(...texts) {
            // Parts of one element can arrive in several calls.
            if (written === null) {
                written = "";
                queueMicrotask(() => {
                    const html = written;
                    written = null;
                    (document.body ?? document.documentElement).append(...parse(html));
                });
            }
            written += texts.join("");
        },
        writeln(...texts) { document.write(...texts, "\n"); },
        open() { return document; },
        close() {},
    });
    if (missing("onload")) globalThis.onload = null;

    // --- The browser ---------------------------------------------------------
    const nativeDialog = tools?.dialog;
    const permOrigin = here.origin && here.origin !== "null" ? here.origin : here.href;
    add("navigator", {
        userAgent: agent, appVersion: agent.replace("Mozilla/", ""), appName: "Netscape", appCodeName: "Mozilla", product: "Gecko",
        productSub: "20030107", vendor: "", platform: "Win32", language: "en-US", languages: ["en-US", "en"], onLine: true,
        cookieEnabled: web && allowCookies, hardwareConcurrency: 4, deviceMemory: 4, maxTouchPoints: 0, webdriver: false, doNotTrack: "1", plugins: [], mimeTypes: [],
        pdfViewerEnabled: false, globalPrivacyControl: true, javaEnabled: () => false,
        permissions: {
            async query(descriptor) {
                const name = String(descriptor?.name ?? "");
                if (!name) throw new TypeError("Permission descriptor requires a name");
                const state = nativeDialog ? nativeDialog.queryPermission(permOrigin, name) : "prompt";
                return Object.assign(new EventTarget(), { name, state, onchange: null });
            },
        },
        sendBeacon(url, body) {
            fetch(url, { method: "POST", body, mode: "no-cors" });
            return true;
        },
    });
    if (missing("Notification")) {
        class Notification extends EventTarget {
            static get permission() {
                const s = nativeDialog ? nativeDialog.queryPermission(permOrigin, "notifications") : "prompt";
                return s === "prompt" ? "default" : s;
            }
            static async requestPermission(cb) {
                const s = nativeDialog ? nativeDialog.requestPermission(permOrigin, "notifications") : "denied";
                if (typeof cb === "function") cb(s);
                return s;
            }
            constructor(title, options = {}) {
                super();
                this.title = String(title ?? "");
                this.body = String(options?.body ?? "");
            }
            close() {}
        }
        add("Notification", Notification);
    }
    add("screen", {
        get width() { return innerWidth; }, get height() { return innerHeight; }, get availWidth() { return innerWidth; },
        get availHeight() { return innerHeight; }, colorDepth: 24, pixelDepth: 24, orientation: { type: "landscape-primary", angle: 0 },
    });
    const simple = {
        origin: here.origin, name: "", closed: false, length: 0, frames: globalThis, frameElement: null, status: "",
        isSecureContext: here.protocol === "https:" || /^(localhost|127\.0\.0\.1)$/.test(here.hostname), crossOriginIsolated: false,
        screenX: 0, screenY: 0, screenLeft: 0, screenTop: 0,
        open(url = "", where = "_blank") {
            if (/^_(self|top|parent)$/.test(where)) go(url, false);
            else if (url) tell("open", { url: new URL(String(url), document.baseURI).href, beside: true });
            return null;
        },
        alert(text = "") {
            const msg = text === undefined ? "" : String(text);
            if (nativeDialog) nativeDialog.alert(permOrigin, msg);
            else console.warn(msg);
        },
        confirm(text = "") {
            const msg = text === undefined ? "" : String(text);
            return nativeDialog ? Boolean(nativeDialog.confirm(permOrigin, msg)) : false;
        },
        prompt(text = "", fallback = "") {
            const msg = text === undefined ? "" : String(text);
            const def = fallback === undefined ? "" : String(fallback);
            return nativeDialog ? nativeDialog.prompt(permOrigin, msg, def) : null;
        },
        close() {}, print() {}, focus() {}, blur() {}, stop() {}, moveTo() {}, resizeTo() {},
        postMessage(data, options) {
            const wanted = typeof options === "object" ? options?.targetOrigin ?? "/" : options ?? "/";
            if (!["*", "/", here.origin].includes(wanted)) return;
            const copy = structuredClone(data);
            later(() => globalThis.dispatchEvent(new MessageEvent("message", { data: copy, origin: here.origin, source: globalThis })));
        },
        requestIdleCallback: (task) => setTimeout(() => {
            // Pages wait for the next time if what's left is less than they need, so this has to be true.
            const end = performance.now() + 50;
            task({ didTimeout: false, timeRemaining: () => Math.max(0, end - performance.now()) });
        }, 1),
        cancelIdleCallback: (id) => clearTimeout(id),
        reportError(error) { later(() => { throw error; }); },
    };
    for (const [name, value] of Object.entries(simple)) if (missing(name)) add(name, value);
    add("visualViewport", Object.assign(new EventTarget(), { scale: 1, offsetLeft: 0, offsetTop: 0, pageLeft: 0, pageTop: 0 }));
    Object.defineProperties(visualViewport, { width: { get: () => innerWidth }, height: { get: () => innerHeight } });

    // --- matchMedia ----------------------------------------------------------
    const pixels = (length) => parseFloat(length) * (/r?em$/.test(length) ? 16 : 1);
    const traits = {
        width: () => innerWidth, height: () => innerHeight, resolution: () => devicePixelRatio,
        orientation: () => (innerWidth > innerHeight ? "landscape" : "portrait"),
        "prefers-color-scheme": () => "light", "prefers-reduced-motion": () => "no-preference", "prefers-contrast": () => "no-preference",
        hover: () => "hover", "any-hover": () => "hover", pointer: () => "fine", "any-pointer": () => "fine", "display-mode": () => (document.fullscreenElement ? "fullscreen" : "browser"),
    };
    const holds = (text) => {
        const condition = text.trim().replace(/^\(|\)$/g, "").trim();
        if (/^(all|screen|only screen|only all)$/.test(condition)) return true;
        const [, side, name, value] = /^(?:(min|max)-)?([a-z-]+)\s*(?::\s*(.+))?$/.exec(condition) ?? [];
        if (!traits[name]) return false;
        const now = traits[name]();
        if (value === undefined) return now !== "none" && Boolean(now);
        const wanted = typeof now === "number" ? pixels(value) : value.trim();
        return side === "min" ? now >= wanted : side === "max" ? now <= wanted : now === wanted;
    };
    const fits = (query) => query.toLowerCase().split(",").some((part) => {
        const not = /^\s*not\s+/.test(part);
        return not !== part.replace(/^\s*not\s+/, "").split(/\s+and\s+/).every(holds);
    });
    if (missing("matchMedia")) add("matchMedia", (media) => {
        media = String(media);
        const list = Object.assign(new EventTarget(), { media, onchange: null });
        let before = fits(media);
        Object.defineProperty(list, "matches", { get: () => fits(media) });
        list.addListener = (task) => list.addEventListener("change", task);
        list.removeListener = (task) => list.removeEventListener("change", task);
        globalThis.addEventListener("resize", () => {
            const matches = fits(media);
            if (matches === before) return;
            before = matches;
            list.dispatchEvent(Object.assign(new Event("change"), { matches, media }));
        });
        return list;
    });
