#!/usr/bin/env python3
"""Measure Camera Raw's Contrast and its photo-dependent pivot.

`render` has Photoshop 2026 (Camera Raw) render synthetic-d65.dng with Contrast at
±25, ±50, ±75 and ±100 and keeps the patch means in --refs (outside the repository).
It refuses to start while Photoshop has documents open.

`table` fits the chart's Contrast curves (as scripts/corpus/parametric-curve.py fits its
curves: brightest and darkest ProPhoto channel of every patch, gamma-2.2 Hermite
spline) and prints them as `CONTRAST_CHART` and `CONTRAST_PIVOT` for
crates/rawmakase-engine/src/develop/basic_tone_data.rs: 64 bin centres in encoded ProPhoto RGB, at the
engine's slider positions (-100, -50, -25, 25, 50, 100).

`pivot` needs RAWMAKASE_CORPUS with the Camera Raw photo references
(camera-raw-photos/, Contrast cases and default.json per photo). For each photo it
finds the pivot that moves the chart's curve onto Camera Raw's (a power warp of
gamma-2.2 encoded values, the same for every amount), then fits the pivot to the mean
encoded luminance of the default render's blocks and the middle of their 1st and 99th
percentiles, and prints the fit with its leave-one-out error. The chart's own pivot is
one more point.

`pivot-dataset` refits the raw pivot (`PIVOT_FIT` in
crates/rawmakase-engine/src/develop/basic_tone.rs) on the dataset's frozen Camera Raw
references (tests/corpus/README.md, Camera Raw parity): every `contrast-train` and
`contrast-validation` set, default and Contrast ±25, ±50 and ±100. For each photo it
finds the pivot that moves the engine's `CONTRAST_CHART` onto Camera Raw's renders,
reads the median of the default render's block luminances and the photo's `p999` (the
99.9th percentile of its scene luminance, log2) from a `rawmakase render --tap
scene-input --rule-dump` of it, fits the pivot to both on the training photos and
prints the fit with its leave-one-out error and its error on the validation photos,
beside the mean-and-range rule's. It needs RAWMAKASE_DATASET, a release build
(--rawmakase) and the profile library with Adobe Standard (--data-dir), and tifffile
and Pillow besides numpy.

Requires numpy. Run from the repository root:
  python3 scripts/corpus/contrast-curve.py render|table|pivot [--refs FILE]
  python3 scripts/corpus/contrast-curve.py pivot-dataset --rawmakase BUILD --data-dir LIBRARY
"""
import argparse
import importlib.util
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np

sys.dont_write_bytecode = True
HERE = Path(__file__).parent
_spec = importlib.util.spec_from_file_location('parametric', HERE / 'parametric-curve.py')
parametric = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(parametric)
charts = parametric.charts
CORPUS = parametric.CORPUS

AMOUNTS = [-100, -75, -50, -25, 25, 50, 75, 100]
TABLE_AMOUNTS = [-100, -50, -25, 25, 50, 100]
CENTRES = (np.arange(64) + 0.5) / 64
CONTRAST_CASES = {'contrast+50': 50, 'Contrast2012+25': 25, 'Contrast2012-25': -25, 'Contrast2012+50': 50,
                  'Contrast2012-50': -50, 'Contrast2012+100': 100, 'Contrast2012-100': -100}


def encode(v):
    v = np.clip(v, 0, None)
    return np.where(v <= 0.0031308, v * 12.92, 1.055 * v ** (1 / 2.4) - 0.055)


def to_gamma(v):
    return parametric.decode(np.clip(np.asarray(v, float), 0, 1)) ** (1 / parametric.GAMMA)


def from_gamma(w):
    return encode(np.clip(w, 0, 1) ** parametric.GAMMA)


def render(refs):
    cases = [{'name': 'default', 'settings': {}}] + [
        {'name': f'contrast{a:+d}', 'settings': {'Contrast2012': f'{a:+d}'}} for a in AMOUNTS]
    original = parametric.cases
    parametric.cases = lambda: cases
    try:
        parametric.render(refs)
    finally:
        parametric.cases = original


def curves(refs):
    """The chart's Contrast at each amount, in encoded ProPhoto RGB at CENTRES."""
    data = json.loads(refs.read_text())
    layout = json.loads((CORPUS / 'charts/layout.json').read_text())['patches']
    out = {}
    for a in AMOUNTS:
        g = parametric.fit_curve(data['default'], data[f'contrast{a:+d}'], layout)
        out[a] = from_gamma(np.interp(to_gamma(CENTRES), parametric.GRID, g))
    d = out[50] - CENTRES
    i = np.where((d[:-1] < 0) & (d[1:] >= 0))[0][-1]
    pivot = CENTRES[i] - d[i] * (CENTRES[i + 1] - CENTRES[i]) / (d[i + 1] - d[i])
    return out, float(pivot)


def table(refs):
    out, pivot = curves(refs)
    print('pub(super) const CONTRAST_CHART: [[f32; 64]; 6] = [')
    for a in TABLE_AMOUNTS:
        print('    [')
        for i in range(0, 64, 11):
            print('        ' + ', '.join(f'{v:.4f}' for v in out[a][i:i + 11]) + ',')
        print('    ],')
    print('];')
    print(f'pub(super) const CONTRAST_PIVOT: f32 = {pivot:.4f};')


def blocks(path):
    return np.asarray(json.loads(Path(path).read_text())['blocks'], float) / 65535


def pro(rgb):
    return encode(np.clip(parametric.decode(rgb) @ parametric.SRGB_TO_PRO.T, 0, 1))


def rgb_tone(base, f):
    p = pro(base)
    lo, hi = p.min(1, keepdims=True), p.max(1, keepdims=True)
    a, b = f(lo), f(hi)
    q = np.where(hi - lo > 1e-8, a + (b - a) * (p - lo) / np.maximum(hi - lo, 1e-8), a)
    back = np.linalg.inv(parametric.SRGB_TO_PRO)
    return encode(np.clip(parametric.decode(np.clip(q, 0, 1)) @ back.T, 0, 1))


def moved(curve, chart_pivot, pivot):
    k = np.log(to_gamma(chart_pivot)) / np.log(to_gamma(pivot))
    return lambda v: from_gamma(to_gamma(np.interp(from_gamma(to_gamma(v) ** k), CENTRES, curve)) ** (1 / k))


def statistics(rgb):
    lum = encode(np.clip(parametric.decode(rgb) @ np.array([0.2126, 0.7152, 0.0722]), 1e-5, 1))
    return lum.mean(), (np.percentile(lum, 1) + np.percentile(lum, 99)) / 2


def pivot_fit(refs):
    corpus = os.environ.get('RAWMAKASE_CORPUS')
    if not corpus:
        sys.exit('Set RAWMAKASE_CORPUS: the photo references stay outside the repository.')
    out, chart_pivot = curves(refs)
    root = Path(corpus) / 'camera-raw-photos'
    rows = []
    for default in sorted(root.rglob('default.json')):
        found = [(default.parent / f'{c}.json', a) for c, a in CONTRAST_CASES.items()
                 if (default.parent / f'{c}.json').exists()]
        if not found:
            continue
        base = blocks(default)
        candidates = np.arange(0.33, 0.8, 0.005)
        error = [sum(np.abs(rgb_tone(base, moved(out[a], chart_pivot, p)) - blocks(path)).mean()
                     for path, a in found) for p in candidates]
        rows.append((default.parent.relative_to(root), candidates[int(np.argmin(error))], *statistics(base)))
    data = json.loads(refs.read_text())
    chart = np.asarray(data['default'], float) / 65535
    x = np.array([[r[2], r[3], 1] for r in rows] + [[*statistics(chart), 1]])
    y = np.array([r[1] for r in rows] + [chart_pivot])
    fit = np.linalg.lstsq(x, y, rcond=None)[0]
    loo = [y[i] - x[i] @ np.linalg.lstsq(np.delete(x, i, 0), np.delete(y, i), rcond=None)[0] for i in range(len(y))]
    print(f'{len(rows)} photos and the chart; pivots {y.min():.3f}-{y.max():.3f} (spread {y.std():.3f})')
    print(f'pivot = {fit[2]:.3f} + {fit[0]:.3f} mean + {fit[1]:.3f} middle; '
          f'leave-one-out error {np.sqrt(np.mean(np.square(loo))):.3f}')


def engine_chart():
    """The engine's `CONTRAST_CHART` rows by slider amount, and `CONTRAST_PIVOT`."""
    src = (HERE.parent.parent / 'crates/rawmakase-engine/src/develop/basic_tone_data.rs').read_text()
    body = src[src.index('const CONTRAST_CHART'):src.index('const CONTRAST_PIVOT')]
    rows = np.array([float(v) for v in re.findall(r'\d\.\d{4}', body)][:6 * 64]).reshape(6, 64)
    pivot = float(re.search(r'CONTRAST_PIVOT: f32 = ([\d.]+)', src).group(1))
    return dict(zip(TABLE_AMOUNTS, rows)), pivot


def block_means(a):
    """An image's means in blocks 48 across, as `basic_tone::blocks` takes them."""
    h, w = a.shape[:2]
    rows = max(1, round(48 * h / w))
    return np.array([a[r * h // rows:(r + 1) * h // rows, c * w // 48:(c + 1) * w // 48].reshape(-1, 3).mean(0)
                     for r in range(rows) for c in range(48)])


def scene_p999(args, raw, xmp):
    """The photo's `p999` as the engine measures it, from a stage tap's dumped measures
    (`pipeline/tone.rs`: sensor white, max, dark, p99, p999)."""
    with tempfile.TemporaryDirectory() as tmp:
        dump = Path(tmp) / 'rule'
        env = dict(os.environ, RAWMAKASE_DATA_DIR=str(args.data_dir), XDG_DATA_HOME=tmp)
        done = subprocess.run([str(args.rawmakase), 'render', str(raw), str(Path(tmp) / 'tap.tif'), '--tap',
                               'scene-input', '--rule-dump', str(dump), '--overwrite', '--xmp', str(xmp)],
                              capture_output=True, text=True, env=env)
        if done.returncode:
            sys.exit(f'{raw}: the stage tap failed:\n{done.stderr}')
        measures = np.fromfile(dump.with_suffix('.measures'), dtype=np.float32)
    if len(measures) < 5:
        sys.exit(f'{args.rawmakase} dumps no p999: build it from a checkout with `PhotoMeasures::p999`')
    return float(measures[4])


def pivot_dataset(args):
    import gate
    dataset = Path(os.environ.get('RAWMAKASE_DATASET', ''))
    if not (dataset / 'references').is_dir():
        sys.exit('Set RAWMAKASE_DATASET: the frozen Camera Raw references stay outside the repository.')
    chart, chart_pivot = engine_chart()
    candidates = np.arange(0.10, 0.90, 0.0025)
    # The engine holds a pivot within these (`basic_tone::PIVOT_MIN`, `PIVOT_MAX`), so a
    # photo whose best pivot lies outside is fitted as the nearest the engine can give.
    bounds = (0.3, 0.75)
    rows = []
    for split in ('train', 'validation'):
        for refs in sorted(dataset.glob(f'references/camera-raw-*/contrast-{split}')):
            frozen = json.loads((refs / 'references.json').read_text())
            for i, photo in enumerate(frozen['photos']):
                cases = {c['name']: c for c in frozen['cases'] if c['photo'] == i}
                read = lambda name: block_means(gate.reduce(gate.reference_srgb(refs / cases[name]['reference'])))
                base = read('default')
                amounts = [(read(f'contrast{a:+d}'), a) for a in TABLE_AMOUNTS if f'contrast{a:+d}' in cases]
                error = [np.mean([np.abs(rgb_tone(base, moved(chart[a], chart_pivot, p)) - t).mean()
                                  for t, a in amounts]) for p in candidates]
                lum = encode(np.clip(parametric.decode(base) @ np.array([0.2126, 0.7152, 0.0722]), 1e-5, 1))
                mean, middle = statistics(base)
                p999 = scene_p999(args, dataset / photo['raw'], refs / cases['default']['xmp'])
                rows.append((split, candidates[int(np.argmin(error))], np.median(lum), p999, mean, middle))
                print(f'{split} {refs.parent.name}/{refs.name}/{i}: pivot {rows[-1][1]:.3f}', file=sys.stderr)
    train = [r for r in rows if r[0] == 'train']
    held = [r for r in rows if r[0] == 'validation']
    x = np.array([[r[2], r[3], 1] for r in train])
    y = np.clip([r[1] for r in train], *bounds)
    fit = np.linalg.lstsq(x, y, rcond=None)[0]
    loo = [y[i] - x[i] @ np.linalg.lstsq(np.delete(x, i, 0), np.delete(y, i), rcond=None)[0] for i in range(len(y))]
    rms = lambda v: float(np.sqrt(np.mean(np.square(v))))
    old = lambda r: np.clip(0.577 + 0.568 * r[4] - 0.689 * r[5], *bounds)
    # The engine holds `p999` to the training photos' range (`P999_RANGE`, printed below).
    p999 = [r[3] for r in train]
    reach = (np.floor(min(p999) * 10) / 10, np.ceil(max(p999) * 10) / 10)
    new = lambda r: np.clip(fit[2] + fit[0] * r[2] + fit[1] * np.clip(r[3], *reach), *bounds)
    print(f'{len(train)} training and {len(held)} validation photos; pivots {min(r[1] for r in rows):.3f}-'
          f'{max(r[1] for r in rows):.3f}')
    print(f'pivot = {fit[2]:.4f} + {fit[0]:.4f} median + {fit[1]:.4f} p999; leave-one-out error '
          f'{rms(loo):.3f} (mean-and-range rule {rms([old(r) - t for r, t in zip(train, y)]):.3f}), validation '
          f'{rms([new(r) - np.clip(r[1], *bounds) for r in held]):.3f} '
          f'(rule {rms([old(r) - np.clip(r[1], *bounds) for r in held]):.3f})')
    print(f'const PIVOT_FIT: [f32; 3] = [{fit[2]:.4f}, {fit[0]:.4f}, {fit[1]:.4f}];')
    print(f'const P999_RANGE: [f32; 2] = [{reach[0]:.1f}, {reach[1]:.1f}];  (validation photos too: '
          f'{min(r[3] for r in rows):.2f} to {max(r[3] for r in rows):.2f})')


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('step', choices=['render', 'table', 'pivot', 'pivot-dataset'])
    p.add_argument('--refs', type=Path, default=Path(tempfile.gettempdir()) / 'contrast-refs.json',
                   help='patch means of the chart renders (kept outside the repository)')
    p.add_argument('--rawmakase', type=Path, help='pivot-dataset: a release build')
    p.add_argument('--data-dir', type=Path, help='pivot-dataset: the profile library with Adobe Standard')
    args = p.parse_args()
    if args.step == 'pivot-dataset':
        if not args.rawmakase or not args.data_dir:
            p.error('pivot-dataset needs --rawmakase and --data-dir')
        args.rawmakase, args.data_dir = args.rawmakase.resolve(), args.data_dir.resolve()
        pivot_dataset(args)
        return
    {'render': render, 'table': table, 'pivot': pivot_fit}[args.step](args.refs)


if __name__ == '__main__':
    main()
