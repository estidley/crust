export const directUrl = import.meta.url;
export const indirectUrl = (() => {
    const meta = import.meta;
    return meta.url;
})();
export const resolved = import.meta.resolve("./mod.js");
export const literal = "import.meta.url";
