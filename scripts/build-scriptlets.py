#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Convert uBlock Origin's scriptlets (GPL-3.0, src/js/resources/) into
tab-separated adblock-rust resources (name, aliases, dependencies, permission,
base64 source; lists comma-separated) by reading the sources as text; nothing is run.

Usage: python3 -I build-scriptlets.py UBO_SOURCE_DIR OUT.tsv
"""
import base64, pathlib, re, sys

src, out = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
files = sorted((src / 'src/js/resources').glob('*.js')) + [src / 'src/js/jsonpath.js', src / 'src/js/arglist-parser.js', src / 'src/js/urlskip.js']
text = '\n'.join(path.read_text() for path in files)

def source(ident):
    # uBO style: top-level declarations start at column 0 and end at the first column-0 `}`.
    match = re.search(rf'^(?:export )?((?:async )?(?:function|class) {ident}\b.*?^\}})', text, re.M | re.S)
    if not match:
        sys.exit(f'missing source for {ident}')
    return match.group(1)

def strings(body, key):
    match = re.search(rf'\b{key}:\s*\[(.*?)\]', body, re.S)
    return re.findall(r"[\w.'-]+", match.group(1)) if match else []

entries = []
for fn, body in re.findall(r'^registerScriptlet\((\w+),\s*\{(.*?)^\}\);', text, re.M | re.S):
    entries.append((fn, body))
for body in re.findall(r'^builtinScriptlets\.push\(\{(.*?)^\}\);', text, re.M | re.S):
    entries.append((re.search(r'\bfn:\s*(\w+)', body).group(1), body))

names = {fn: re.search(r"\bname:\s*'([^']+)'", body).group(1) for fn, body in entries}
resources = []
for fn, body in entries:
    deps = [d.strip("'") if d.startswith("'") else names[d] for d in strings(body, 'dependencies')]
    aliases = [a.strip("'") for a in strings(body, 'aliases')]
    # Permission 1: only filters parsed as trusted (uBO's own lists) may use requiresTrust scriptlets.
    trusted = '1' if re.search(r'\brequiresTrust:\s*true', body) else '0'
    resources.append('\t'.join([names[fn], ','.join(aliases), ','.join(deps), trusted,
                                base64.b64encode(source(fn).encode()).decode()]))
    assert all(d in names.values() for d in deps), f'unresolved dependency in {names[fn]}'

assert len(resources) > 100 and 'json-prune.js' in names.values()
out.write_text('\n'.join(resources) + '\n')
print(f'{len(resources)} scriptlets')
