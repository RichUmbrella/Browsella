#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Convert uBlock Origin's scriptlets (GPL-3.0, src/js/resources/) into
tab-separated adblock-rust resources (name, aliases, dependencies, permission,
base64 source; lists comma-separated) by reading the sources as text; nothing is run.

With a second output, also the harmless files uBlock Origin answers blocked requests with
(name, aliases, extension, permission, base64 content).

Usage: python3 -I build-scriptlets.py UBO_SOURCE_DIR OUT.tsv [REDIRECTS_OUT.tsv]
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
for fn, body in re.findall(r'^registerScriptlet\((\w+)\s*,\s*\{(.*?)^\}\);', text, re.M | re.S):
    entries.append((fn, body))
for body in re.findall(r'^builtinScriptlets\.push\(\{(.*?)^\}\);', text, re.M | re.S):
    entries.append((re.search(r'\bfn:\s*(\w+)', body).group(1), body))

# A spelling the patterns above don't know must stop the build: rules for a missing scriptlet do nothing, silently.
declared = len(re.findall(r'^(?:registerScriptlet|builtinScriptlets\.push)\(', text, re.M))
assert len(entries) == declared, f'read {len(entries)} of {declared} scriptlets'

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

if len(sys.argv) > 3:
    table = (src / 'src/js/redirect-resources.js').read_text()
    redirects = []
    for name, body in re.findall(r"^    \[ '([^']+)', \{(.*?)^    \} \]", table, re.M | re.S):
        # Pages of uBlock Origin's own need its extension.
        if 'params:' in body:
            continue
        alias = re.search(r'\balias:\s*(\[.*?\]|\'[^\']+\')', re.sub(r'/\*.*?\*/', '', body), re.S)
        aliases = re.findall(r"'([^']+)'", alias.group(1)) if alias else []
        content = (src / 'src/web_accessible_resources' / name).read_bytes()
        trusted = '1' if 'requiresTrust: true' in body else '0'
        redirects.append('\t'.join([name, ','.join(aliases), name.rpartition('.')[2] if '.' in name else 'txt', trusted,
                                    base64.b64encode(content).decode()]))
    assert len(redirects) == len(re.findall(r"^    \[ '", table, re.M)) - table.count('params:'), 'unread redirect resource'
    pathlib.Path(sys.argv[3]).write_text('\n'.join(redirects) + '\n')
    print(f'{len(redirects)} redirect resources')
