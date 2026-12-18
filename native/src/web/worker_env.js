
    // --- Minimal worker environment (skips DOM/elements/shadow/canvas/media) ---
    const here = new URL(location.href);
    Object.defineProperty(document, "baseURI", { get: () => here.href, configurable: true });
    const workerLocation = {
        toString: () => here.href,
        get origin() { return here.origin; },
    };
    for (const part of ["href", "protocol", "host", "hostname", "port", "pathname", "search", "hash"]) {
        Object.defineProperty(workerLocation, part, { enumerable: true, get: () => here[part] });
    }
    Object.defineProperty(globalThis, "location", { configurable: true, get: () => workerLocation });
    add("navigator", {
        userAgent: agent,
        appVersion: agent.replace("Mozilla/", ""),
        appName: "Netscape",
        appCodeName: "Mozilla",
        product: "Gecko",
        productSub: "20030107",
        vendor: "",
        platform: "Win32",
        language: "en-US",
        languages: ["en-US", "en"],
        onLine: true,
        hardwareConcurrency: 4,
        deviceMemory: 4,
        webdriver: false,
        doNotTrack: "1",
        globalPrivacyControl: true,
    });
    if (missing("origin")) add("origin", here.origin);
    if (missing("isSecureContext")) add("isSecureContext", here.protocol === "https:" || /^(localhost|127\.0\.0\.1)$/.test(here.hostname));
    if (missing("crossOriginIsolated")) add("crossOriginIsolated", false);
    if (missing("reportError")) add("reportError", (error) => { later(() => { throw error; }); });
