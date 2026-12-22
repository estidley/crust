    // --- Parts of formatted numbers, and relative times ---------------------------
    // The engine writes numbers. These say which part of the text is what.
    {
    const define = (proto, members) => {
        for (const [name, value] of Object.entries(members)) if (!(name in proto)) Object.defineProperty(proto, name, { value, writable: true, configurable: true });
    };
    const DIGIT = /\p{Nd}/u;
    /** The signs between the digits of a number, for each language. */
    const signs = new Map();
    const signsOf = (format) => {
        const { locale, numberingSystem } = format.resolvedOptions();
        const key = `${locale} ${numberingSystem}`;
        if (!signs.has(key)) {
            const between = [...new Intl.NumberFormat(locale, { numberingSystem, useGrouping: true, minimumFractionDigits: 1 }).format(1234567.5)].filter((sign) => !DIGIT.test(sign));
            signs.set(key, { decimal: between.at(-1), group: between.length > 1 ? between[0] : null });
        }
        return signs.get(key);
    };
    const numberParts = (format, value) => {
        const text = format.format(value);
        const { style, currency, notation } = format.resolvedOptions();
        const parts = [];
        const put = (type, value) => {
            const last = parts.at(-1);
            if (last?.type === type && type !== "group") last.value += value;
            else parts.push({ type, value });
        };
        const { decimal, group } = signsOf(format);
        const all = [...text];
        let part = "integer";
        all.forEach((sign, at) => {
            const isInside = DIGIT.test(all[at - 1] ?? "") && DIGIT.test(all[at + 1] ?? "");
            if (DIGIT.test(sign)) put(part, sign);
            else if (sign === decimal && isInside && part === "integer") {
                put("decimal", sign);
                part = "fraction";
            } else if (sign === group && isInside && part === "integer") put("group", sign);
            else if (/[-\u2212]/.test(sign) && part === "exponentInteger") put("exponentMinusSign", sign);
            else if (/[-\u2212]/.test(sign)) put("minusSign", sign);
            else if (sign === "+") put("plusSign", sign);
            else if (/[%\u066a]/.test(sign)) put("percentSign", sign);
            else if (sign === "E" && DIGIT.test(all[at - 1] ?? "") && notation !== "compact") {
                put("exponentSeparator", sign);
                part = "exponentInteger";
            } else if (sign === "\u221e") put("infinity", sign);
            else if (/[\s()\u200e\u200f]/.test(sign)) put("literal", sign);
            else put("word", sign);
        });
        const word = { currency: currency ? "currency" : "literal", unit: "unit" }[style] ?? (notation === "compact" ? "compact" : "literal");
        for (const one of parts) if (one.type === "word") one.type = one.value === "NaN" ? "nan" : word;
        return parts;
    };
    const range = (format, from, to) => {
        if (from === undefined || to === undefined) throw new TypeError("A range needs a start and an end");
        const [start, end] = [format.format(from), format.format(to)];
        return start === end ? start : `${start} \u2013 ${end}`;
    };
    define(Intl.NumberFormat.prototype, {
        formatToParts(value) { return numberParts(this, value); },
        formatRange(from, to) { return range(this, from, to); },
    });

    define(Intl.DateTimeFormat.prototype, { formatRange(from, to) { return range(this, from, to); } });

    // Only English so far, which this says when asked.
    if (!Intl.RelativeTimeFormat) {
        const UNITS = ["year", "quarter", "month", "week", "day", "hour", "minute", "second"];
        const NARROW = { year: "y", quarter: "q", month: "mo", week: "w", day: "d", hour: "h", minute: "min", second: "s" };
        const SHORT = { year: "yr.", quarter: "qtr.", month: "mo.", week: "wk.", day: "day", hour: "hr.", minute: "min.", second: "sec." };
        const NEAR = { day: ["yesterday", "today", "tomorrow"], second: [null, "now", null] };
        class RelativeTimeFormat {
            #numeric;
            #style;
            constructor(locales, { numeric = "always", style = "long" } = {}) {
                if (!["always", "auto"].includes(numeric)) throw new RangeError(`${numeric} isn't a value for numeric`);
                if (!["long", "short", "narrow"].includes(style)) throw new RangeError(`${style} isn't a value for style`);
                Intl.getCanonicalLocales(locales);
                this.#numeric = numeric;
                this.#style = style;
            }
            static supportedLocalesOf(locales) { return Intl.getCanonicalLocales(locales).filter((locale) => /^en\b/.test(locale)); }
            #parts(value, unit) {
                value = Number(value);
                unit = String(unit).replace(/s$/, "");
                if (!Number.isFinite(value)) throw new RangeError("The value has to be finite");
                if (!UNITS.includes(unit)) throw new RangeError(`${unit} isn't a unit of time`);
                const isPast = value < 0 || Object.is(value, -0);
                if (this.#numeric === "auto") {
                    const name = this.#style === "long" ? unit : SHORT[unit];
                    const words = NEAR[unit] ?? [`last ${name}`, `this ${name}`, `next ${name}`];
                    const word = (value === -1 || value === 0 || value === 1) && words[value + 1];
                    if (word) return [{ type: "literal", value: word }];
                }
                const amount = Math.abs(value);
                const name = this.#style === "narrow" ? NARROW[unit]
                    : this.#style === "short" ? ` ${SHORT[unit]}${amount !== 1 && (unit === "day" || unit === "quarter") ? "s" : ""}`.replace(".s", "s.")
                    : ` ${unit}${amount === 1 ? "" : "s"}`;
                const number = new Intl.NumberFormat("en").formatToParts(amount).map((part) => ({ ...part, unit }));
                return isPast ? [...number, { type: "literal", value: `${name} ago` }] : [{ type: "literal", value: "in " }, ...number, { type: "literal", value: name }];
            }
            format(value, unit) { return this.#parts(value, unit).map((part) => part.value).join(""); }
            formatToParts(value, unit) { return this.#parts(value, unit); }
            resolvedOptions() { return { locale: "en", style: this.#style, numeric: this.#numeric, numberingSystem: "latn" }; }
        }
        Object.defineProperty(RelativeTimeFormat.prototype, Symbol.toStringTag, { value: "Intl.RelativeTimeFormat", configurable: true });
        Object.defineProperty(Intl, "RelativeTimeFormat", { value: RelativeTimeFormat, writable: true, configurable: true });
    }
    }
