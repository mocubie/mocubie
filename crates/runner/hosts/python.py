"""Mocubie Python adapter, supplied by the host and run in the package environment."""
from copy import deepcopy
import importlib.util
import inspect
import json
import math
import os
import re
import socket
import sys
import threading
import traceback
from decimal import Decimal
from types import MappingProxyType, SimpleNamespace


request = json.loads(sys.stdin.readline())
if os.name == "nt":
    fd = os.open(request["endpoint"], os.O_WRONLY | os.O_BINARY)
    events = os.fdopen(fd, "wb")
else:
    connection = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    connection.connect(request["endpoint"])
    events = connection.makefile("wb")
events.write((request.pop("token") + "\n").encode("ascii"))
events.flush()
lock = threading.Lock()
sequence = 0


def emit(kind, **data):
    global sequence
    with lock:
        message = dict(seq=sequence + 1, type=kind, **data)
        line = json.dumps(message, ensure_ascii=False, allow_nan=False, separators=(",", ":"))
        events.write((line + "\n").encode("utf-8"))
        events.flush()
        sequence += 1


class AppFailure(BaseException):
    pass


class AppSkip(BaseException):
    pass


class TranslationError(ValueError):
    pass


# The host resolves the fallback chain once for this invocation. Keep that
# snapshot separate from the fields exposed to the app and its helpers.
_messages = MappingProxyType(request["ctx"].pop("messages", None) or {})
_identifier = re.compile(r"[A-Za-z][A-Za-z0-9_]*")
_token = re.compile(r"{{|}}|{([A-Za-z][A-Za-z0-9_]*)}|[{}]")


def decimal_text(value):
    if value == 0:
        return "0"
    text = str(value)
    if "e" in text:
        text = format(Decimal(text), "f")
    return text.removesuffix(".0")


class Context(SimpleNamespace):
    def t(self, key, /, **values):
        if type(key) is not str or not _identifier.fullmatch(key):
            raise TranslationError("Expected a message key")
        if key not in _messages:
            raise TranslationError(f"Unknown message: {key}")
        template = _messages[key]
        if not isinstance(template, str) or not template.strip():
            raise TranslationError(f"Invalid template: {key}")
        args = {}
        for name, value in values.items():
            if not _identifier.fullmatch(name):
                raise TranslationError(f"Invalid argument name for message {key}")
            if type(value) is str:
                args[name] = value
            elif type(value) is int or (type(value) is float and math.isfinite(value)):
                try:
                    args[name] = decimal_text(value)
                except ValueError:
                    raise TranslationError(f"Number too large for message {key}: {name}") from None
            else:
                raise TranslationError(f"Message {key} expects a string or finite number for {name}")
        unused = set(args)

        def replace(match):
            if match[0] in ("{{", "}}"):
                return match[0][0]
            name = match[1]
            if not name:
                raise TranslationError(f"Invalid template: {key}")
            if name not in args:
                raise TranslationError(f"Missing argument for message {key}: {name}")
            unused.discard(name)
            return args[name]

        # Callables keep replacement values literal, including braces and slashes.
        result = _token.sub(replace, template)
        if unused:
            raise TranslationError(f"Unexpected argument for message {key}: {min(unused)}")
        return result

    @property
    def cancelled(self):
        return os.path.exists(request["cancel"])

    def progress(self, values):
        emit("progress", **values)

    def log(self, message, level="info"):
        emit("log", message=message, level=level)

    def details(self, value):
        emit("details", value=value)

    def item(self, value):
        emit("item", value=value)

    def output(self, key, value):
        emit("output", key=key, value=value)

    def append(self, key, part):
        emit("append", key=key, part=part)

    def summary(self, value):
        emit("summary", value=value)

    def fail(self, error):
        self._failure = error
        raise AppFailure()

    def abort(self, error):
        self._abort = True
        self.fail(error)

    def skip(self, message=""):
        if not getattr(self, "_in_main", False):
            raise ValueError("skip requires an application main call")
        if not isinstance(message, str):
            raise TypeError("Expected a skip message string")
        self._skip = AppSkip(message)
        raise self._skip


def drive_path(path):
    # CreateJunction adds its own NT namespace prefix. Python can already
    # have one in sys.prefix when the interpreter path approaches MAX_PATH.
    if path.startswith("\\\\?\\") and path[5:7] == ":\\":
        return path[4:]
    return path


def shorten_managed_imports(temp):
    # Native libraries may load their own sibling DLLs with MAX_PATH-limited
    # Win32 calls. A verbatim prefix breaks parent-relative package resources.
    # Give this process a shorter spelling of the same managed site-packages.
    if os.name != "nt" or request.get("localDependencies") or sys.prefix == sys.base_prefix:
        return
    site = drive_path(os.path.join(sys.prefix, "Lib", "site-packages"))
    alias = drive_path(os.path.join(temp, ".site"))
    if len(site.encode("utf-16-le", "surrogatepass")) < 380 or len(alias) >= len(site):
        return
    for index, path in enumerate(sys.path):
        if os.path.normcase(drive_path(path)) != os.path.normcase(site):
            continue
        try:
            import _winapi
            import atexit

            if os.path.lexists(alias):
                return
            _winapi.CreateJunction(site, alias)
            if not os.path.samefile(path, alias):
                remove_alias(alias)
                return
            # Remove the link only. The runner also owns the unique scratch
            # directory and removes it without following links on cancellation.
            atexit.register(remove_alias, alias)
            sys.path[index] = alias
            retry_long_dll_paths(site, alias)
        except (AttributeError, ImportError, OSError):
            # Unsupported filesystem. Leave standard resolution untouched.
            pass
        return


def retry_long_dll_paths(site, alias):
    # Some libraries resolve a junction back to its full path before calling
    # ctypes. Retry only ERROR_FILENAME_EXCED_RANGE inside this exact venv.
    import ctypes

    load = getattr(ctypes, "_dlopen", None)
    if load is None:
        return
    prefix = os.path.normcase(site) + os.sep

    def load_library(name, *args):
        try:
            return load(name, *args)
        except OSError as error:
            if getattr(error, "winerror", None) != 206 or not isinstance(name, str):
                raise
            path = drive_path(os.path.normpath(name))
            if not os.path.normcase(path).startswith(prefix):
                raise
            return load(os.path.join(alias, path[len(prefix):]), *args)

    ctypes._dlopen = load_library


def remove_alias(path):
    try:
        os.rmdir(path)
    except OSError:
        pass


def invoke(ctx):
    path = request["entry"]
    # Ignore bytecode left by an editor even for same-size, same-second edits.
    sys.pycache_prefix = ctx.paths.temp
    shorten_managed_imports(ctx.paths.temp)
    sys.path[:0] = [os.path.dirname(path), ctx.paths.package]
    spec = importlib.util.spec_from_file_location("_mocubie_entry", path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    # Run synchronous code outside an event loop. Awaitable hooks and main
    # share a single loop so async clients created in setup remain usable.
    loop = None

    def call(function, context, *, main=False):
        nonlocal loop
        context._in_main = main
        result = function(context)
        if inspect.isawaitable(result):
            if loop is None:
                import asyncio
                loop = asyncio.new_event_loop()
            result = loop.run_until_complete(result)
        # A previous failure must not prevent an async teardown from running.
        if hasattr(context, "_failure"):
            raise AppFailure()
        if main and hasattr(context, "_skip"):
            raise context._skip
        return result

    try:
        if request["helper"]:
            return call(module.main, ctx)
        ctx.state = call(module.setup, ctx) if hasattr(module, "setup") else None
        try:
            if ctx.batch is None:
                return call(module.main, ctx, main=True)
            run_batch(ctx, module.main, call)
        finally:
            if hasattr(module, "teardown"):
                call(module.teardown, ctx)
    finally:
        if loop is not None:
            loop.run_until_complete(loop.shutdown_asyncgens())
            loop.close()


class Batch:
    def __init__(self, spec):
        self.files = tuple(spec["files"])
        self.root = spec["root"]
        self.total = len(self.files)
        self.index = self.relativePath = self.stem = None
        self._indices = None
        self._open = True

    def select(self, files):
        if not self._open or self._indices is not None:
            raise ValueError("Select once during setup")
        lookup = {name: i for i, name in enumerate(request["batch"]["files"])}
        selected = list(files)
        if any(f not in lookup for f in selected) or len(set(selected)) != len(selected):
            raise ValueError("Expected distinct paths from batch.files")
        self._indices = [lookup[f] for f in selected]
        self.total = len(selected)


def context():
    ctx = Context(**deepcopy(request["ctx"]))
    ctx.paths = SimpleNamespace(**ctx.paths)
    ctx.batch = ctx.state = None
    return ctx


def run_batch(ctx, main, call):
    from copy import copy

    spec = request["batch"]
    batch = ctx.batch
    batch._open = False
    indices = batch._indices if batch._indices is not None else list(range(len(spec["files"])))
    emit("selection", indices=indices)
    plan = json.loads(sys.stdin.readline())
    if "error" in plan:
        ctx.fail(plan["error"])
    batch.total = len(plan["items"])
    check = ctx.params.get("onError") == "stop"
    stopped = False
    for index, item in enumerate(plan["items"]):
        if ctx.cancelled:
            break
        source = spec["files"][item["index"]]
        emit("begin", index=index, total=batch.total, stopped=stopped, value={
            "id": str(index + 1), "status": "running", "source": source,
            "label": item["relativePath"], "retryKey": item["retryKey"]})
        if stopped:
            emit("done", status="skipped", stopped=True)
            continue
        current = context()
        current.state = ctx.state
        current.batch = copy(batch)
        current.batch.index = index
        current.batch.relativePath = item["relativePath"]
        current.batch.stem = item["stem"]
        current.inputs[spec["input"]] = source
        if spec["outputDir"]:
            current.params[spec["outputDir"]] = item["outputDir"]
        try:
            value = call(main, current, main=True)
            if ctx.cancelled:
                break
            emit("done", status="success", value=value, check=check)
            if check:
                stopped = json.loads(sys.stdin.readline())["failed"]
            continue
        except AppSkip as skip:
            emit("done", status="skipped", message=str(skip))
            continue
        except AppFailure:
            error = current._failure
        except Exception as exc:
            error = {"code": "exception", "message": str(exc) or type(exc).__name__}
        if ctx.cancelled:
            break
        emit("done", status="failed", message=error["message"], error=error)
        if getattr(current, "_abort", False):
            ctx.fail(error)
        stopped = check


ctx = context()
if request["batch"]:
    ctx.batch = Batch(request["batch"])
try:
    result = invoke(ctx)
    if hasattr(ctx, "_failure"):
        raise AppFailure()
    emit("return", value=result)
except AppSkip as skip:
    emit("skip", message=str(skip))
except AppFailure:
    emit("error", value=ctx._failure)
except BaseException as error:
    # A malformed positional call fails before entering t(). Its traceback
    # can include a source line with literal interpolation values.
    message = str(error) or type(error).__name__
    bad_call = isinstance(error, TypeError) and message.startswith("Context.t() ")
    if not isinstance(error, TranslationError) and not bad_call:
        traceback.print_exc()
    emit("error", value={"code": "exception", "message": message})
finally:
    events.close()
