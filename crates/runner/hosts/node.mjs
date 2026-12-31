import { createInterface } from "node:readline";
import { existsSync, realpathSync } from "node:fs";
import { createConnection } from "node:net";
import { once } from "node:events";
import { dirname, isAbsolute, join, relative, sep } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { createRequire, isBuiltin, registerHooks } from "node:module";

const input = createInterface({ input: process.stdin })[Symbol.asyncIterator]();
const request = JSON.parse((await input.next()).value);
const events = createConnection(request.endpoint);
await once(events, "connect");
events.write(request.token + "\n");
delete request.token;
let sequence = 0;
let failure, skipped, abort, inMain;
class AppSkip extends Error {}

function emit(type, data) {
    const line = JSON.stringify({ ...data, type, seq: sequence + 1 }, (_, value) => {
        if ((typeof value === "number" && !Number.isFinite(value)) ||
            ["undefined", "symbol", "function"].includes(typeof value)) {
            throw new TypeError("Expected JSON data from application");
        }
        return value;
    });
    events.write(line + "\n");
    sequence++;
}

class TranslationError extends TypeError {}

// The host has already applied the per-key language fallback chain.
const messages = Object.freeze(request.ctx.messages ?? {});
delete request.ctx.messages;
const identifier = /^[A-Za-z][A-Za-z0-9_]*$/;

function decimalText(value) {
    const text = String(value);
    if (!text.includes("e")) return text;
    // Number.toString uses exponents only outside the fixed-point range.
    const [mantissa, exponent] = text.split("e");
    const digits = mantissa.replace(/[-.]/g, "");
    const point = 1 + Number(exponent);
    return (value < 0 ? "-" : "") + (point < 0
        ? "0." + "0".repeat(-point) + digits
        : digits.padEnd(point, "0"));
}

function translate(key, values = {}) {
    if (typeof key !== "string" || !identifier.test(key)) {
        throw new TranslationError("Expected a message key");
    }
    if (!Object.hasOwn(messages, key)) throw new TranslationError("Unknown message: " + key);
    const template = messages[key];
    if (typeof template !== "string" || !template.trim()) {
        throw new TranslationError("Invalid template: " + key);
    }
    if (arguments.length > 2 || !values || typeof values !== "object" || Array.isArray(values)) {
        throw new TranslationError("Expected named arguments for message " + key);
    }
    const args = new Map();
    for (const name of Reflect.ownKeys(values)) {
        if (typeof name !== "string" || !identifier.test(name)) {
            throw new TranslationError("Invalid argument name for message " + key);
        }
        let value;
        try { value = values[name]; }
        catch { throw new TranslationError("Unreadable argument for message " + key + ": " + name); }
        if (typeof value === "string") args.set(name, value);
        else if (Number.isFinite(value)) args.set(name, decimalText(value));
        else throw new TranslationError("Message " + key + " expects a string or finite number for " + name);
    }
    const unused = new Set(args.keys());
    const result = template.replace(/{{|}}|{([A-Za-z][A-Za-z0-9_]*)}|[{}]/g, (part, name) => {
        if (part === "{{" || part === "}}") return part[0];
        if (!name) throw new TranslationError("Invalid template: " + key);
        if (!args.has(name)) throw new TranslationError("Missing argument for message " + key + ": " + name);
        unused.delete(name);
        return args.get(name);
    });
    if (unused.size) {
        throw new TranslationError("Unexpected argument for message " + key + ": " + [...unused].sort()[0]);
    }
    return result;
}

function context(batch = null, state = null) {
    return {
        ...structuredClone(request.ctx), batch, state,
        t: translate,
        get cancelled() { return existsSync(request.cancel); },
        progress: values => emit("progress", values),
        log: (message, level = "info") => emit("log", { message, level }),
        details: value => emit("details", { value }),
        item: value => emit("item", { value }),
        output: (key, value) => emit("output", { key, value }),
        append: (key, part) => emit("append", { key, part }),
        summary: value => emit("summary", { value }),
        fail(error) {
            failure = error;
            throw new Error("Application stopped");
        },
        abort(error) {
            abort = true;
            this.fail(error);
        },
        skip(message = "") {
            if (!inMain) throw new Error("skip requires an application main call");
            if (typeof message !== "string") throw new TypeError("Expected a skip message string");
            skipped = new AppSkip(message);
            throw skipped;
        },
    };
}

const spec = request.batch;
let indices, selectionClosed = false;
const ctx = context();
if (spec) {
    ctx.batch = {
        files: Object.freeze(spec.files), root: spec.root, total: spec.files.length,
        index: null, relativePath: null, stem: null,
        select(files) {
            if (selectionClosed || indices) throw new Error("Select once during setup");
            const lookup = new Map(spec.files.map((file, i) => [file, i]));
            const selection = Array.from(files);
            if (new Set(selection).size !== selection.length || selection.some(f => !lookup.has(f))) {
                throw new Error("Expected distinct paths from batch.files");
            }
            indices = selection.map(f => lookup.get(f));
            this.total = selection.length;
        },
    };
}

async function call(fn, current, main = false) {
    inMain = main;
    try {
        const result = await fn(current);
        if (failure !== undefined) throw new Error("Application stopped");
        if (skipped) throw skipped;
        return result;
    } finally {
        inMain = false;
        skipped = undefined;
    }
}

async function runBatch(main) {
    selectionClosed = true;
    emit("selection", { indices: indices ?? spec.files.map((_, i) => i) });
    const plan = JSON.parse((await input.next()).value);
    if (plan.error) ctx.fail(plan.error);
    const total = ctx.batch.total = plan.items.length;
    const check = ctx.params.onError === "stop";
    let stopped = false;
    for (const [index, item] of plan.items.entries()) {
        if (ctx.cancelled) break;
        const source = spec.files[item.index];
        const { relativePath, stem, retryKey } = item;
        emit("begin", { index, total, stopped, value: {
            id: String(index + 1), status: "running", source, label: relativePath, retryKey,
        } });
        if (stopped) {
            emit("done", { status: "skipped", stopped: true });
            continue;
        }
        const current = context({ ...ctx.batch, index, relativePath, stem }, ctx.state);
        current.inputs[spec.input] = source;
        if (spec.outputDir) current.params[spec.outputDir] = item.outputDir;
        try {
            const value = await call(main, current, true);
            if (ctx.cancelled) break;
            emit("done", { status: "success", value: value ?? null, check });
            if (check) stopped = JSON.parse((await input.next()).value).failed;
        } catch (exception) {
            if (ctx.cancelled) break;
            if (exception instanceof AppSkip && failure === undefined) {
                emit("done", { status: "skipped", message: exception.message });
                continue;
            }
            const error = failure ?? { code: "exception", message: String(exception?.message || exception || "Application failed") };
            emit("done", { status: "failed", message: error.message, error });
            if (abort) throw exception;
            failure = undefined;
            stopped = check;
        }
    }
}

async function invoke(entry, main) {
    if (request.helper) return call(main, ctx);
    const setup = entry.setup ?? entry.default?.setup;
    const teardown = entry.teardown ?? entry.default?.teardown;
    if (setup) ctx.state = await call(setup, ctx);
    try {
        return spec ? await runBatch(main) : await call(main, ctx, true);
    } finally {
        if (teardown) await call(teardown, ctx);
    }
}

function inside(root, path) {
    if (!root) return false;
    const part = relative(root, path);
    return !isAbsolute(part) && part !== ".." && !part.startsWith(".." + sep);
}

function installResolver() {
    const source = realpathSync.native(ctx.paths.package);
    const managed = request.modules && realpathSync.native(request.modules);
    const local = request.localDependencies;
    if (local && (!managed || managed !== realpathSync.native(join(source, "node_modules")))) {
        throw new Error("Expected the development folder's node_modules");
    }
    const links = new Set();
    // npm link and workspace packages can resolve outside the source tree.
    // Accept only an explicit entry in this project's node_modules. Native
    // resolution alone can walk up to an unrelated ancestor installation.
    function linkedPackage(specifier, file) {
        const parts = specifier.split("/").slice(0, specifier.startsWith("@") ? 2 : 1);
        if (parts.some(part => !part || part === "." || part === ".." || /[\\:]/.test(part))) return false;
        const path = join(managed, ...parts);
        if (!existsSync(path)) return false;
        const root = realpathSync.native(path);
        if (!inside(root, file)) return false;
        links.add(root);
        return true;
    }
    const anchor = managed && pathToFileURL(join(dirname(managed), "package.json"));
    const fromEnvironment = anchor && createRequire(anchor);

    registerHooks({
        resolve(specifier, context, next) {
            if (isBuiltin(specifier)) return next(specifier, context);
            const dependency = context.parentURL?.startsWith("file:") &&
                inside(managed, fileURLToPath(context.parentURL));
            const bare = !/^(?:[./#\\]|[a-zA-Z][a-zA-Z0-9+.-]*:)/.test(specifier);
            const requireMode = Array.from(context.conditions).includes("require");
            function unavailable() {
                const message = "Module unavailable in this package's " +
                    (local ? "local" : "managed") + " environment: " + specifier;
                throw Object.assign(new Error(message), {
                    code: requireMode ? "MODULE_NOT_FOUND" : "ERR_MODULE_NOT_FOUND",
                });
            }

            let result;
            if (!local && bare && !dependency) {
                if (!anchor) unavailable();
                // CommonJS keeps the original parent module even when a hook
                // overrides parentURL. Resolve with the correct export conditions.
                if (requireMode) {
                    const url = pathToFileURL(fromEnvironment.resolve(specifier));
                    result = { url: url.href, shortCircuit: true };
                } else {
                    result = next(specifier, { ...context, parentURL: anchor.href });
                }
            } else {
                // Keep source-relative imports and npm's nested dependency tree.
                result = next(specifier, context);
            }

            // Node can walk up to an ancestor node_modules. Check the actual
            // file as well as the lookup base, including explicit paths and links.
            if (result.url.startsWith("file:")) {
                const file = realpathSync.native(fileURLToPath(result.url));
                if (inside(managed, file)) return result;
                if (local) {
                    if (inside(source, file) || Array.from(links).some(root => inside(root, file)) ||
                        (bare && linkedPackage(specifier, file))) return result;
                    unavailable();
                }
                const sourceFile = !bare && !dependency && inside(source, file) &&
                    !relative(source, file).split(sep).some(part => part.toLowerCase() === "node_modules");
                if (!sourceFile) unavailable();
            }
            return result;
        },
    });
}

try {
    installResolver();
    const entry = await import(pathToFileURL(request.entry));
    const main = entry.main ?? entry.default?.main;
    if (typeof main !== "function") throw new TypeError("Expected an exported main(ctx)");
    const result = await invoke(entry, main);
    if (failure !== undefined) throw new Error("Application stopped");
    emit("return", { value: result ?? null });
} catch (error) {
    if (error instanceof AppSkip && failure === undefined) {
        emit("skip", { message: error.message });
    } else {
        if (failure === undefined && !(error instanceof TranslationError)) console.error(error);
        emit("error", { value: failure ?? {
            code: "exception", message: String(error?.message || error || "Application failed"),
        } });
    }
}
process.stdin.destroy();
events.end();
await once(events, "finish");
events.destroy();
