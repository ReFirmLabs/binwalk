"""
binwalk3: the signature-scanning part of the Python ``binwalk`` v2 module,
backed by the Rust binwalk library.

Supported v2 API: ``scan()`` with file names or ``string=True``, the
``signature``, ``quiet``, ``carve``, ``dd``, ``extract`` and ``directory``
options, the ``Result``/``Error``/module/``Extractor`` objects, and
``ModuleException`` (also at ``binwalk.core.exceptions.ModuleException``).

Other binwalk v2 modules (entropy, hexdump, disasm, ...) have no Rust
equivalent and raise ``NotImplementedError`` when enabled.

binwalk3 also accepts ``include`` and ``exclude`` lists of signature names.
"""

import os
import re
import types

import _binwalk3

__all__ = [
    "scan",
    "ModuleException",
    "core",
    "Error",
    "Extractor",
    "File",
    "Result",
    "SignatureModule",
]


class ModuleException(Exception):
    pass


core = types.SimpleNamespace(
    exceptions=types.SimpleNamespace(ModuleException=ModuleException)
)

CARVE_CHUNK_SIZE = 1024 * 1024

SHORT_FLAGS = {
    "--signature": "signature",
    "-B": "signature",
    "--quiet": "quiet",
    "-q": "quiet",
    "--carve": "carve",
    "-C": "carve",
    "--extract": "extract",
    "-e": "extract",
}

OPTIONS = {
    "signature": False,
    "quiet": False,
    "carve": False,
    "dd": None,
    "extract": False,
    "directory": None,
    "string": False,
    "include": None,
    "exclude": None,
}


class File:
    def __init__(self, path):
        self.path = path
        self.name = os.path.basename(path) if path is not None else None


class Result:
    def __init__(self, module, file, hit):
        self.module = module
        self.file = file
        self.offset = hit["offset"]
        self.description = hit["description"]
        self.name = hit["name"]
        self.id = hit["id"]
        self.size = hit["size"]
        self.confidence = hit["confidence"]
        self.always_display = hit["always_display"]
        self.extraction_declined = hit["extraction_declined"]
        self.valid = True
        self.display = True
        self.extract = not hit["extraction_declined"]
        self.plot = True


class Error:
    def __init__(self, module, file, description, exception=None):
        self.module = module
        self.file = file
        self.description = description
        self.exception = exception
        self.offset = None
        self.valid = False
        self.display = True
        self.extract = False
        self.plot = False


class ExtractDetails:
    def __init__(self, files, command):
        self.files = files
        self.command = command


class FileExtraction:
    def __init__(self):
        self.carved = {}
        self.extracted = {}


class Extractor:
    """Carved and extracted data, keyed by scanned file path, as in binwalk v2."""

    def __init__(self):
        self.output = {}

    def file_output(self, path):
        return self.output.setdefault(path, FileExtraction())


class SignatureModule:
    name = "Signature"
    title = "Signature Scan"

    def __init__(self, extractor):
        self.results = []
        self.errors = []
        self.extractor = extractor


def _parse_options(args, kwargs):
    options = dict(OPTIONS)
    inputs = []
    for arg in args:
        if isinstance(arg, str) and arg in SHORT_FLAGS:
            options[SHORT_FLAGS[arg]] = True
        elif isinstance(arg, str) and arg.startswith("-") and arg != "-":
            raise NotImplementedError("binwalk3 does not support the option %r" % arg)
        else:
            inputs.append(arg)

    for key, value in kwargs.items():
        if key not in options:
            if value:
                raise NotImplementedError(
                    "binwalk3 does not support the option %r" % key
                )
            continue
        options[key] = value

    dd = options["dd"]
    if dd is None:
        options["dd"] = []
    elif isinstance(dd, str):
        options["dd"] = [dd]
    else:
        options["dd"] = list(dd)
    return options, inputs


def _parse_dd_rules(rules):
    """Turn v2 style 'description regex[:extension[:command]]' rules into (regex, extension) pairs."""
    parsed = []
    for rule in rules:
        parts = rule.split(":")
        extension = parts[1] if len(parts) > 1 and parts[1] else "bin"
        parsed.append((re.compile(parts[0], re.IGNORECASE), extension))
    return parsed


def _copy_range(src, dst, start, end):
    with open(src, "rb") as fi, open(dst, "wb") as fo:
        fi.seek(start)
        remaining = end - start
        while remaining > 0:
            chunk = fi.read(min(remaining, CARVE_CHUNK_SIZE))
            if not chunk:
                break
            fo.write(chunk)
            remaining -= len(chunk)


def _carve(path, hits, rules, directory, extractor):
    file_size = os.path.getsize(path)
    extracted_dir = os.path.join(directory, os.path.basename(path) + ".extracted")
    for hit in hits:
        extension = next(
            (ext for regex, ext in rules if regex.search(hit["description"])), None
        )
        if extension is None:
            continue
        end = hit["offset"] + hit["size"] if hit["size"] else file_size
        os.makedirs(extracted_dir, exist_ok=True)
        dst = os.path.join(extracted_dir, "%X.%s" % (hit["offset"], extension))
        _copy_range(path, dst, hit["offset"], end)
        extractor.file_output(path).carved[hit["offset"]] = dst


def _list_files(directory):
    found = []
    for root, _, names in os.walk(directory):
        for name in names:
            found.append(os.path.join(root, name))
    return sorted(found)


def _to_bytes(data):
    if isinstance(data, str):
        return data.encode()
    return bytes(data)


def scan(*args, **kwargs):
    """
    Scan files (or, with ``string=True``, in-memory data) for file signatures.

    Returns a list with one module object (``SignatureModule``) whose ``results``
    list ``Result`` objects, ``errors`` list ``Error`` objects, and ``extractor``
    describes carved (``carve``/``dd``) and extracted (``extract``) output.
    Returns an empty list if no supported module is enabled, as binwalk v2 does.
    """
    options, inputs = _parse_options(args, kwargs)
    if not (options["signature"] or options["dd"] or options["extract"]):
        return []
    if not inputs:
        raise ModuleException("no input files or data given")

    extractor = Extractor()
    module = SignatureModule(extractor)
    include = options["include"]
    exclude = options["exclude"]
    rules = _parse_dd_rules(options["dd"])
    directory = os.path.abspath(options["directory"] or os.getcwd())

    for target in inputs:
        if options["string"]:
            hits = _binwalk3.scan(_to_bytes(target), include, exclude)
            file = File(None)
        else:
            if not os.path.isfile(target):
                raise ModuleException("%s: no such file" % target)
            path = os.path.abspath(target)
            if options["extract"]:
                os.makedirs(directory, exist_ok=True)
            try:
                analysis = _binwalk3.analyze(
                    path,
                    directory if options["extract"] else None,
                    include,
                    exclude,
                    bool(options["extract"]),
                )
            except RuntimeError as e:
                raise ModuleException(str(e)) from e
            hits = analysis["file_map"]
            file = File(target)

        for hit in hits:
            module.results.append(Result(module.name, file, hit))

        if options["extract"] and not options["string"]:
            offsets = {hit["id"]: hit["offset"] for hit in hits}
            for hit_id, info in analysis["extractions"].items():
                if hit_id not in offsets:
                    continue
                details = ExtractDetails(
                    files=_list_files(info["output_directory"]),
                    command=info["extractor"],
                )
                extractor.file_output(target).extracted[offsets[hit_id]] = details

        if rules and not options["string"]:
            _carve(target, hits, rules, directory, extractor)

    return [module]
