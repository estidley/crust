    // --- Bytes ---------------------------------------------------------------
    // Between Crust and scripts, bytes travel as text with one character each.
    const toLetters = (bytes) => {
        let text = "";
        for (let at = 0; at < bytes.length; at += 8192) text += String.fromCharCode.apply(null, bytes.subarray(at, at + 8192));
        return text;
    };
    const toBytes = (letters) => {
        const bytes = new Uint8Array(letters.length);
        for (let at = 0; at < letters.length; at++) bytes[at] = letters.charCodeAt(at);
        return bytes;
    };
    const encode = (text) => (/^[\x00-\x7f]*$/.test(text) ? text : toLetters(new TextEncoder().encode(text)));
    const decode = (letters) => (/^[\x00-\x7f]*$/.test(letters) ? letters : new TextDecoder().decode(toBytes(letters)));

    const contents = new WeakMap();
    class Blob {
        constructor(parts = [], options = {}) {
            contents.set(this, [...parts].map((part) => lettersOf(part).letters).join(""));
            this.type = String(options.type ?? "").toLowerCase();
        }
        get size() { return contents.get(this).length; }
        slice(from = 0, to = this.size, type = "") {
            const part = new Blob([], { type });
            contents.set(part, contents.get(this).slice(from, to));
            return part;
        }
        text() { return Promise.resolve(decode(contents.get(this))); }
        bytes() { return Promise.resolve(toBytes(contents.get(this))); }
        arrayBuffer() { return this.bytes().then((bytes) => bytes.buffer); }
        stream() { return streamOf(contents.get(this)); }
    }
    class File extends Blob {
        constructor(parts, name, options = {}) {
            super(parts, options);
            this.name = String(name);
            this.lastModified = options.lastModified ?? Date.now();
        }
    }
    add("Blob", Blob);
    add("File", File);
    const blobs = new Map();
    URL.createObjectURL = (blob) => {
        const address = `blob:${location.origin}/${crypto.randomUUID()}`;
        blobs.set(address, blob);
        return address;
    };
    // Pages often take an address back right after a click on it, but still want the file.
    const leaving = new Map();
    URL.revokeObjectURL = (address) => {
        if (!blobs.has(address)) return;
        leaving.set(address, blobs.get(address));
        blobs.delete(address);
        setTimeout(() => leaving.delete(address), 3000);
    };
    const keepBlob = (address, name) => {
        const blob = blobs.get(address) ?? leaving.get(address);
        if (blob instanceof Blob) tell("keep", { name, url: dataUrl(blob) });
    };
    const dataUrl = (blob) => `data:${blob.type || "application/octet-stream"};base64,${btoa(contents.get(blob))}`;
    const blobContent = (address) => (blobs.get(address) instanceof Blob ? dataUrl(blobs.get(address)) : address);
    add("FileReader", class FileReader extends EventTarget {
        readyState = 0;
        result = null;
        error = null;
        #read(value) {
            this.readyState = 1;
            later(() => {
                this.readyState = 2;
                this.result = value();
                this.dispatchEvent(new ProgressEvent("load"));
                this.dispatchEvent(new ProgressEvent("loadend"));
            });
        }
        readAsText(blob) { this.#read(() => decode(contents.get(blob))); }
        readAsDataURL(blob) { this.#read(() => dataUrl(blob)); }
        readAsArrayBuffer(blob) { this.#read(() => toBytes(contents.get(blob)).buffer); }
        abort() {}
    });

    class FormData {
        #pairs;
        constructor(form, submitter) { this.#pairs = form ? entries(form, submitter) : []; }
        #value(value, name) { return value instanceof Blob ? (value instanceof File && !name ? value : new File([value], name ?? "blob", { type: value.type })) : String(value); }
        append(key, value, name) { this.#pairs.push([String(key), this.#value(value, name)]); }
        set(key, value, name) {
            this.delete(key);
            this.append(key, value, name);
        }
        get(key) { return this.#pairs.find((pair) => pair[0] === key)?.[1] ?? null; }
        getAll(key) { return this.#pairs.filter((pair) => pair[0] === key).map((pair) => pair[1]); }
        has(key) { return this.#pairs.some((pair) => pair[0] === key); }
        delete(key) { this.#pairs = this.#pairs.filter((pair) => pair[0] !== key); }
        forEach(task, self) { for (const [key, value] of this.#pairs) task.call(self, value, key, this); }
        *entries() { yield* this.#pairs; }
        *keys() { for (const [key] of this.#pairs) yield key; }
        *values() { for (const [, value] of this.#pairs) yield value; }
        [Symbol.iterator]() { return this.entries(); }
    }
    add("FormData", FormData);

    /** What to send for a body, and what kind of thing it is. */
    const lettersOf = (body) => {
        if (body === null || body === undefined) return { letters: "" };
        if (body instanceof URLSearchParams) return { letters: body.toString(), type: "application/x-www-form-urlencoded;charset=UTF-8" };
        if (body instanceof Blob) return { letters: contents.get(body), type: body.type || undefined };
        if (body instanceof ArrayBuffer) return { letters: toLetters(new Uint8Array(body)) };
        if (ArrayBuffer.isView(body)) return { letters: toLetters(new Uint8Array(body.buffer, body.byteOffset, body.byteLength)) };
        if (body instanceof FormData) {
            const edge = `----crust${crypto.randomUUID()}`;
            const quote = (text) => encode(text).replace(/"/g, "%22").replace(/\r|\n/g, " ");
            const parts = [...body].map(([key, value]) => (typeof value === "string"
                ? `--${edge}\r\nContent-Disposition: form-data; name="${quote(key)}"\r\n\r\n${encode(value)}\r\n`
                : `--${edge}\r\nContent-Disposition: form-data; name="${quote(key)}"; filename="${quote(value.name)}"\r\n` +
                  `Content-Type: ${value.type || "application/octet-stream"}\r\n\r\n${contents.get(value)}\r\n`));
            return { letters: `${parts.join("")}--${edge}--\r\n`, type: `multipart/form-data; boundary=${edge}` };
        }
        return { letters: encode(String(body)), type: "text/plain;charset=UTF-8" };
    };
    /** A stream that gives everything at once. */
    const streamOf = (letters) => {
        let left = letters;
        const read = () => {
            const value = left === null ? undefined : toBytes(left);
            left = null;
            return Promise.resolve({ done: value === undefined, value });
        };
        return {
            locked: false,
            getReader: () => ({ read, releaseLock() {}, cancel: () => Promise.resolve(), closed: Promise.resolve() }),
            cancel: () => Promise.resolve(),
            async *[Symbol.asyncIterator]() { for (let part = await read(); !part.done; part = await read()) yield part.value; },
        };
    };

    // --- fetch ---------------------------------------------------------------
    const bodies = new WeakMap();
    class Body {
        get bodyUsed() { return bodies.get(this).used; }
        get body() {
            if (bodies.get(this).empty) return null;
            const own = this.#take();
            return streamOf(own.letters ?? encode(own.text));
        }
        #take() {
            const own = bodies.get(this);
            if (own.used) throw new TypeError("The body was already read");
            own.used = true;
            return own;
        }
        async text() {
            const own = this.#take();
            return own.text ?? decode(own.letters);
        }
        async json() { return JSON.parse(await this.text()); }
        async bytes() {
            const own = this.#take();
            return toBytes(own.letters ?? encode(own.text));
        }
        async arrayBuffer() { return (await this.bytes()).buffer; }
        async blob() { return new Blob([await this.bytes()], { type: this.headers.get("content-type") ?? "" }); }
        async formData() {
            const data = new FormData();
            for (const [key, value] of new URLSearchParams(await this.text())) data.append(key, value);
            return data;
        }
    }
    const keepBody = (owner, body) => {
        const { letters, type } = lettersOf(body);
        bodies.set(owner, { letters, used: false, empty: body === null || body === undefined });
        if (type && !owner.headers.has("content-type")) owner.headers.set("content-type", type);
    };
    class Request extends Body {
        constructor(input, init = {}) {
            super();
            const from = input instanceof Request ? input : null;
            this.url = from ? from.url : new URL(String(input), document.baseURI).href;
            this.method = String(init.method ?? from?.method ?? "GET");
            if (/^(get|head|post|put|delete|options)$/i.test(this.method)) this.method = this.method.toUpperCase();
            this.headers = new Headers(init.headers ?? from?.headers);
            this.credentials = init.credentials ?? from?.credentials ?? "same-origin";
            this.mode = init.mode ?? from?.mode ?? "cors";
            this.cache = init.cache ?? "default";
            this.redirect = init.redirect ?? "follow";
            this.signal = init.signal ?? from?.signal ?? new AbortSignal();
            if (init.body !== undefined && init.body !== null && /^(GET|HEAD)$/.test(this.method)) throw new TypeError("GET can't have a body");
            keepBody(this, init.body);
            if (from && init.body === undefined) bodies.set(this, { ...bodies.get(from) });
        }
        clone() { return new Request(this); }
    }
    class Response extends Body {
        constructor(body = null, init = {}) {
            super();
            const status = Number(init.status ?? 200);
            if (status < 200 || status > 599) throw new RangeError(`${status} is not a status`);
            Object.assign(this, { status, statusText: String(init.statusText ?? ""), headers: new Headers(init.headers), url: "", type: "default", redirected: false });
            keepBody(this, body);
        }
        get ok() { return this.status >= 200 && this.status <= 299; }
        clone() {
            if (this.bodyUsed) throw new TypeError("The body was already read");
            const copy = Object.assign(new Response(), this, { headers: new Headers(this.headers) });
            bodies.set(copy, { ...bodies.get(this) });
            return copy;
        }
        static error() { return Object.assign(new Response(), { status: 0, type: "error" }); }
        static json(value, init = {}) {
            const reply = new Response(JSON.stringify(value), init);
            reply.headers.set("content-type", "application/json");
            return reply;
        }
        static redirect(url, status = 302) { return new Response(null, { status, headers: { location: url } }); }
    }
    add("Request", Request);
    add("Response", Response);
    const readReply = (answer, asked) => {
        const reply = Object.assign(new Response(), {
            status: answer.status, statusText: answer.reason, url: answer.url, headers: new Headers(answer.headers),
            type: "basic", redirected: answer.url !== asked.split("#")[0],
        });
        bodies.set(reply, { text: answer.text, letters: answer.bytes, used: false });
        return reply;
    };
    add("fetch", function fetch(input, init) {
        return new Promise((done, failed) => {
            const wanted = new Request(input, init);
            const { signal, url } = wanted;
            if (signal.aborted) return failed(signal.reason);
            if (blobs.has(url)) return done(new Response(blobs.get(url)));
            const own = bodies.get(wanted);
            signal.addEventListener("abort", () => failed(signal.reason));
            request("fetch", {
                url, method: wanted.method, headers: [...wanted.headers], body: own.empty ? null : own.letters ?? encode(own.text),
                cookies: wanted.credentials !== "omit",
            }, (answer) => {
                if (answer.error === undefined) done(readReply(answer, url));
                else if (wanted.mode === "no-cors" && !answer.blocked) done(Object.assign(new Response(), { status: 0, type: "opaque" }));
                else failed(new TypeError(`Crust couldn't load ${url}: ${answer.error}`));
            });
        });
    });

    // --- XMLHttpRequest ------------------------------------------------------
    class XMLHttpRequest extends EventTarget {
        static UNSENT = 0;
        static OPENED = 1;
        static HEADERS_RECEIVED = 2;
        static LOADING = 3;
        static DONE = 4;
        readyState = 0;
        status = 0;
        statusText = "";
        responseURL = "";
        responseType = "";
        timeout = 0;
        withCredentials = false;
        upload = new EventTarget();
        #asked = null;
        #headers = null;
        #text = "";
        #value = null;
        #stop = null;
        #mime = "";
        get responseText() { return this.#text; }
        get response() { return /^(|text)$/.test(this.responseType) ? this.#text : this.#value; }
        get responseXML() { return this.#text && typeof makeDocument === "function" ? makeDocument(this.#text) : null; }
        open(method, url, async = true) {
            this.abort();
            this.#asked = { method, url: new URL(String(url), document.baseURI).href, headers: new Headers(), async };
            this.#headers = null;
            this.#text = "";
            this.#value = null;
            this.status = 0;
            this.#move(1);
        }
        setRequestHeader(name, value) { this.#asked.headers.append(name, value); }
        overrideMimeType(type) { this.#mime = type; }
        getResponseHeader(name) { return this.#headers?.get(name) ?? null; }
        getAllResponseHeaders() { return this.#headers ? [...this.#headers].map(([name, value]) => `${name}: ${value}\r\n`).join("") : ""; }
        abort() {
            this.#stop?.abort();
            this.#stop = null;
        }
        send(body = null) {
            const { method, url, headers, async } = this.#asked;
            if (!async) return this.#sendNow(method, url);
            const stop = (this.#stop = new AbortController());
            const timer = this.timeout ? setTimeout(() => stop.abort("timeout"), this.timeout) : 0;
            const plain = /^(GET|HEAD)$/i.test(method);
            this.#tell("loadstart");
            fetch(url, { method, headers, body: plain ? undefined : body ?? undefined, signal: stop.signal }).then(async (reply) => {
                [this.status, this.statusText, this.responseURL, this.#headers] = [reply.status, reply.statusText, reply.url, reply.headers];
                this.#move(2);
                if (this.responseType === "arraybuffer") this.#value = await reply.arrayBuffer();
                else if (this.responseType === "blob") this.#value = await reply.blob();
                else if (/x-user-defined/.test(this.#mime)) this.#text = toLetters(await reply.bytes());
                else this.#text = await reply.text();
                if (this.responseType === "json") try { this.#value = JSON.parse(this.#text); } catch { this.#value = null; }
                if (this.responseType === "document") this.#value = typeof makeDocument === "function" ? makeDocument(this.#text) : null;
                if (stop.signal.aborted) return;
                this.#end("load");
            }).catch(() => {
                this.status = 0;
                this.#end(stop.signal.reason === "timeout" ? "timeout" : stop.signal.aborted ? "abort" : "error");
            }).finally(() => clearTimeout(timer));
        }
        #sendNow(method, url) {
            if (!/^get$/i.test(method)) throw new DOMException("Crust only waits for GET requests", "NetworkError");
            const [status, address, text] = bridge(url);
            [this.status, this.responseURL, this.#text, this.#headers] = [status, address, text, new Headers()];
            if (this.responseType === "json") this.#value = JSON.parse(text);
            this.#end("load");
        }
        #move(to) {
            this.readyState = to;
            this.dispatchEvent(new Event("readystatechange"));
        }
        #tell(type) { this.dispatchEvent(new ProgressEvent(type, { loaded: this.#text.length, total: this.#text.length })); }
        #end(type) {
            this.#stop = null;
            this.#move(4);
            this.#tell(type);
            this.#tell("loadend");
        }
    }
    Object.assign(XMLHttpRequest.prototype, { UNSENT: 0, OPENED: 1, HEADERS_RECEIVED: 2, LOADING: 3, DONE: 4 });
    add("XMLHttpRequest", XMLHttpRequest);

    // --- WebSocket -----------------------------------------------------------
    class WebSocket extends EventTarget {
        static CONNECTING = 0;
        static OPEN = 1;
        static CLOSING = 2;
        static CLOSED = 3;
        readyState = 0;
        protocol = "";
        extensions = "";
        bufferedAmount = 0;
        binaryType = "blob";
        #id;
        constructor(url, protocols = []) {
            super();
            const address = new URL(String(url), document.baseURI);
            this.url = address.href.replace(/^http/, "ws");
            if (!/^wss?:/.test(this.url)) throw new DOMException(`${url} is not a WebSocket address`, "SyntaxError");
            this.#id = request("socket", { url: this.url, protocols: [protocols].flat().map(String) }, (news) => {
                if (news.socket === "open") {
                    this.readyState = 1;
                    this.protocol = news.protocol;
                    this.dispatchEvent(new Event("open"));
                } else if (news.socket === "message") {
                    const bytes = news.bytes === undefined ? null : toBytes(news.bytes);
                    const data = bytes ? (this.binaryType === "blob" ? new Blob([bytes]) : bytes.buffer) : news.text;
                    this.dispatchEvent(new MessageEvent("message", { data, origin: address.origin }));
                } else if (news.socket === "error") {
                    this.dispatchEvent(new Event("error"));
                } else {
                    this.readyState = 3;
                    this.dispatchEvent(new CloseEvent("close", { code: news.code, reason: news.reason, wasClean: news.clean }));
                }
                return news.socket !== "close";
            });
        }
        send(data) {
            if (this.readyState === 0) throw new DOMException("The connection isn't open yet", "InvalidStateError");
            if (this.readyState !== 1) return;
            tell("send", { id: this.#id, ...(typeof data === "string" ? { text: data } : { bytes: lettersOf(data).letters }) });
        }
        close(code = 1000, reason = "") {
            if (this.readyState > 1) return;
            this.readyState = 2;
            tell("send", { id: this.#id, close: [code, String(reason)] });
        }
    }
    Object.assign(WebSocket.prototype, { CONNECTING: 0, OPEN: 1, CLOSING: 2, CLOSED: 3 });
    add("WebSocket", WebSocket);

