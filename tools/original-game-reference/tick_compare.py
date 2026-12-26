"""Side-by-side tick-by-tick state and paired-frame comparison report generator."""
import hashlib
import html
import json
from pathlib import Path
import re

DEFAULT_MAX_TICKS = 1024
HARD_MAX_TICKS = 100_000
MAX_INPUT_BYTES = 64 << 20
MAX_FRAME_BYTES = 64 << 20
MAX_FRAME_AXIS = 4096
MAX_FRAMES = 1024
SHA256_RE = re.compile(r'^[0-9a-f]{64}$')
VALID_STATUSES = ('match', 'diverge', 'left_only', 'right_only')


def _is_nonneg_int(value):
    return type(value) is int and value >= 0


def _load_json_strict(path, label, ref):
    resolved = Path(path).resolve(strict=True)
    if not resolved.is_file():
        raise ref.Failure(f'{label} must be a regular file: {resolved}')
    size = resolved.stat().st_size
    if size > MAX_INPUT_BYTES:
        raise ref.Failure(f'{label} exceeds {MAX_INPUT_BYTES // (1 << 20)} MiB bound')

    def no_duplicates(pairs):
        out = {}
        for key, value in pairs:
            if key in out:
                raise ref.Failure(f'duplicate JSON field {key!r} in {label}')
            out[key] = value
        return out

    raw = resolved.read_bytes()
    try:
        doc = json.loads(raw.decode('utf-8'), object_pairs_hook=no_duplicates)
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise ref.Failure(f'invalid JSON in {label}: {error}') from error
    return resolved, hashlib.sha256(raw).hexdigest(), doc


def _validate_diff_entry(entry, where, ref):
    if not isinstance(entry, dict):
        raise ref.Failure(f'{where} entry must be an object')
    for key in ('field', 'left', 'right'):
        if not isinstance(entry.get(key), str):
            raise ref.Failure(f'{where} entry requires string {key!r}')
    return {'field': entry['field'], 'left': entry['left'], 'right': entry['right']}


def _format_scalar(value):
    if value is None:
        return 'null'
    if isinstance(value, bool):
        return 'true' if value else 'false'
    if isinstance(value, (int, float)):
        return repr(value)
    if isinstance(value, str):
        return json.dumps(value, ensure_ascii=False)
    return json.dumps(value, sort_keys=True, ensure_ascii=False)


def _diff_values(field, left, right, out):
    if type(left) is not type(right):
        out.append({'field': field, 'left': _format_scalar(left), 'right': _format_scalar(right)})
        return
    if isinstance(left, dict):
        for key in sorted(set(left) | set(right)):
            child = f'{field}.{key}' if field else str(key)
            if key not in left:
                out.append({'field': child, 'left': '<missing>', 'right': _format_scalar(right[key])})
            elif key not in right:
                out.append({'field': child, 'left': _format_scalar(left[key]), 'right': '<missing>'})
            else:
                _diff_values(child, left[key], right[key], out)
        return
    if isinstance(left, list):
        limit = max(len(left), len(right))
        for idx in range(limit):
            child = f'{field}[{idx}]'
            if idx >= len(left):
                out.append({'field': child, 'left': '<missing>', 'right': _format_scalar(right[idx])})
            elif idx >= len(right):
                out.append({'field': child, 'left': _format_scalar(left[idx]), 'right': '<missing>'})
            else:
                _diff_values(child, left[idx], right[idx], out)
        return
    if left != right:
        out.append({'field': field, 'left': _format_scalar(left), 'right': _format_scalar(right)})


def _summarize_tick(entry):
    if 'summary' in entry and entry['summary'] is not None:
        if not isinstance(entry['summary'], str):
            raise ValueError('tick summary must be a string or null')
        return entry['summary']
    state = entry.get('state')
    if state is None:
        return ''
    text = json.dumps(state, sort_keys=True, ensure_ascii=False, separators=(',', ':'))
    if len(text) > 160:
        return text[:157] + '...'
    return text


def _load_side_by_side(path, max_ticks, only_diffs, ref):
    resolved, sha256, doc = _load_json_strict(path, 'side-by-side JSON', ref)
    if not isinstance(doc, dict):
        raise ref.Failure('side-by-side JSON must be an object')
    schema = doc.get('schema')
    if schema not in ('unit-state', 'script-execution'):
        raise ref.Failure(f'unsupported side-by-side schema {schema!r}; expected unit-state or script-execution')
    identical = doc.get('identical')
    if type(identical) is not bool:
        raise ref.Failure('side-by-side JSON requires boolean identical')
    raw_header = doc.get('header_diffs')
    if not isinstance(raw_header, list):
        raise ref.Failure('side-by-side JSON requires list header_diffs')
    header_diffs = [_validate_diff_entry(d, 'header_diffs', ref) for d in raw_header]

    raw_first = doc.get('first_divergence')
    if raw_first is None:
        first_divergence = None
    elif isinstance(raw_first, dict):
        tick = raw_first.get('tick')
        if tick is not None and not _is_nonneg_int(tick):
            raise ref.Failure('first_divergence.tick must be a non-negative integer or null')
        entry = _validate_diff_entry(raw_first, 'first_divergence', ref)
        first_divergence = {'tick': tick, **entry}
    else:
        raise ref.Failure('first_divergence must be an object or null')

    for key in ('total_ticks', 'compared_ticks', 'matching_ticks', 'diverging_ticks'):
        if not _is_nonneg_int(doc.get(key)):
            raise ref.Failure(f'side-by-side JSON requires non-negative integer {key}')
    if doc['compared_ticks'] > doc['total_ticks']:
        raise ref.Failure('compared_ticks exceeds total_ticks')
    if doc['matching_ticks'] + doc['diverging_ticks'] != doc['compared_ticks']:
        raise ref.Failure('matching_ticks + diverging_ticks must equal compared_ticks')
    if type(doc.get('truncated')) is not bool:
        raise ref.Failure('side-by-side JSON requires boolean truncated')

    raw_rows = doc.get('rows')
    if not isinstance(raw_rows, list):
        raise ref.Failure('side-by-side JSON requires list rows')
    rows = []
    for raw_row in raw_rows:
        if not isinstance(raw_row, dict):
            raise ref.Failure('side-by-side row must be an object')
        tick = raw_row.get('tick')
        if not _is_nonneg_int(tick):
            raise ref.Failure('row.tick must be a non-negative integer')
        status = raw_row.get('status')
        if status not in VALID_STATUSES:
            raise ref.Failure(f'row.status must be one of {VALID_STATUSES}, got {status!r}')
        left_val, right_val = raw_row.get('left'), raw_row.get('right')
        if left_val is not None and not isinstance(left_val, str):
            raise ref.Failure('row.left must be a string or null')
        if right_val is not None and not isinstance(right_val, str):
            raise ref.Failure('row.right must be a string or null')
        raw_diffs = raw_row.get('diffs')
        if not isinstance(raw_diffs, list):
            raise ref.Failure('row.diffs must be a list')
        diffs = [_validate_diff_entry(d, 'row.diffs', ref) for d in raw_diffs]
        rows.append({'tick': tick, 'status': status, 'left': left_val, 'right': right_val, 'diffs': diffs})

    first_diverging_tick = None
    if first_divergence is not None and first_divergence['tick'] is not None:
        first_diverging_tick = first_divergence['tick']
    else:
        for row in rows:
            if row['status'] != 'match':
                first_diverging_tick = row['tick']
                break

    truncated = doc['truncated']
    if len(rows) > max_ticks:
        rows = rows[:max_ticks]
        truncated = True
    if only_diffs:
        rows = [row for row in rows if row['status'] != 'match']

    overall_identical = (
        identical
        and not header_diffs
        and doc['diverging_ticks'] == 0
        and all(row['status'] == 'match' for row in rows)
    )
    provenance = {
        'mode': 'side-by-side-json',
        'side_by_side_json': {'path': str(resolved), 'sha256': sha256},
        'caller_provenance': doc.get('provenance'),
        'note': 'Imported side-by-side tick comparison; does not independently attest original-client execution.',
    }
    return {
        'schema': schema,
        'identical': overall_identical,
        'header_diffs': header_diffs,
        'first_divergence': first_divergence,
        'first_diverging_tick': first_diverging_tick,
        'total_ticks': doc['total_ticks'],
        'ticks_compared': doc['compared_ticks'],
        'matching_ticks': doc['matching_ticks'],
        'diverging_ticks': doc['diverging_ticks'],
        'truncated': truncated,
        'rows': rows,
        'provenance': provenance,
    }


def _load_tick_manifest(path, label, ref):
    resolved, sha256, doc = _load_json_strict(path, label, ref)
    if not isinstance(doc, dict):
        raise ref.Failure(f'{label} manifest must be an object')
    schema = doc.get('schema')
    if not isinstance(schema, str) or not schema.strip():
        raise ref.Failure(f'{label} manifest requires non-empty string schema')
    header = doc.get('header', {})
    if not isinstance(header, dict):
        raise ref.Failure(f'{label} manifest header must be an object')
    raw_ticks = doc.get('ticks')
    if not isinstance(raw_ticks, list):
        raise ref.Failure(f'{label} manifest requires list ticks')
    if len(raw_ticks) > HARD_MAX_TICKS:
        raise ref.Failure(f'{label} manifest exceeds hard tick limit of {HARD_MAX_TICKS}')
    ticks = {}
    for entry in raw_ticks:
        if not isinstance(entry, dict):
            raise ref.Failure(f'{label} tick entry must be an object')
        tick = entry.get('tick')
        if not _is_nonneg_int(tick):
            raise ref.Failure(f'{label} tick entry requires non-negative integer tick')
        if tick in ticks:
            raise ref.Failure(f'{label} manifest contains duplicate tick {tick}')
        if 'state' not in entry or not isinstance(entry['state'], (dict, list, str, int, float, bool, type(None))):
            raise ref.Failure(f'{label} tick {tick} requires state field')
        try:
            summary = _summarize_tick(entry)
        except ValueError as error:
            raise ref.Failure(f'{label} tick {tick}: {error}') from error
        ticks[tick] = {'summary': summary, 'state': entry['state']}
    provenance = doc.get('provenance')
    if provenance is not None and not isinstance(provenance, dict):
        raise ref.Failure(f'{label} manifest provenance must be an object')
    return {
        'path': str(resolved),
        'sha256': sha256,
        'schema': schema,
        'header': header,
        'ticks': ticks,
        'provenance': provenance or {'label': label},
    }


def _compare_manifests(left_path, right_path, max_ticks, only_diffs, ref):
    left = _load_tick_manifest(left_path, 'left', ref)
    right = _load_tick_manifest(right_path, 'right', ref)
    if left['schema'] != right['schema']:
        raise ref.Failure(f'incompatible tick schemas: {left["schema"]!r} vs {right["schema"]!r}')

    header_diffs = []
    _diff_values('', left['header'], right['header'], header_diffs)
    first_divergence = None
    if header_diffs:
        first_divergence = {'tick': None, **header_diffs[0]}

    all_ticks = sorted(set(left['ticks']) | set(right['ticks']))
    total_ticks = len(all_ticks)
    matching_ticks = 0
    diverging_ticks = 0
    first_diverging_tick = None
    rows = []
    truncated = False

    for tick in all_ticks:
        l_entry = left['ticks'].get(tick)
        r_entry = right['ticks'].get(tick)
        if l_entry is not None and r_entry is None:
            status = 'left_only'
            diffs = [{'field': 'presence', 'left': 'present', 'right': 'missing'}]
            left_summary, right_summary = l_entry['summary'], None
        elif l_entry is None and r_entry is not None:
            status = 'right_only'
            diffs = [{'field': 'presence', 'left': 'missing', 'right': 'present'}]
            left_summary, right_summary = None, r_entry['summary']
        else:
            diffs = []
            _diff_values('', l_entry['state'], r_entry['state'], diffs)
            status = 'match' if not diffs else 'diverge'
            left_summary, right_summary = l_entry['summary'], r_entry['summary']

        if status == 'match':
            matching_ticks += 1
        else:
            diverging_ticks += 1
            if first_diverging_tick is None:
                first_diverging_tick = tick
            if first_divergence is None:
                first_divergence = {'tick': tick, **diffs[0]}

        if not only_diffs or status != 'match':
            if len(rows) < max_ticks:
                rows.append({
                    'tick': tick,
                    'status': status,
                    'left': left_summary,
                    'right': right_summary,
                    'diffs': diffs,
                })
            else:
                truncated = True

    provenance = {
        'mode': 'paired-manifests',
        'left': {'path': left['path'], 'sha256': left['sha256'], 'declared': left['provenance']},
        'right': {'path': right['path'], 'sha256': right['sha256'], 'declared': right['provenance']},
        'note': 'Paired caller-supplied tick manifests; does not independently attest original-client execution.',
    }
    return {
        'schema': left['schema'],
        'identical': not header_diffs and diverging_ticks == 0,
        'header_diffs': header_diffs,
        'first_divergence': first_divergence,
        'first_diverging_tick': first_diverging_tick,
        'total_ticks': total_ticks,
        'ticks_compared': total_ticks,
        'matching_ticks': matching_ticks,
        'diverging_ticks': diverging_ticks,
        'truncated': truncated,
        'rows': rows,
        'provenance': provenance,
    }


def _validate_frame_clock(clock, label, ref):
    if clock is None:
        return None
    if not isinstance(clock, dict):
        raise ref.Failure(f'{label} must be an object or null')
    return clock


def _load_frames_manifest(path, ref):
    from PIL import Image

    resolved, sha256, doc = _load_json_strict(path, 'frames manifest', ref)
    if not isinstance(doc, dict):
        raise ref.Failure('frames manifest must be an object')
    version = doc.get('version', 1)
    if version != 1 or type(version) is not int:
        raise ref.Failure(f'unsupported frames manifest version {version!r}')
    raw_frames = doc.get('frames')
    if not isinstance(raw_frames, list):
        raise ref.Failure('frames manifest requires list frames')
    if len(raw_frames) > MAX_FRAMES:
        raise ref.Failure(f'frames manifest exceeds {MAX_FRAMES} paired frames')

    base = resolved.parent
    seen_ticks = set()
    validated = []
    for entry in raw_frames:
        if not isinstance(entry, dict):
            raise ref.Failure('frame entry must be an object')
        tick = entry.get('tick')
        if not _is_nonneg_int(tick):
            raise ref.Failure('frame entry requires non-negative integer tick')
        if tick in seen_ticks:
            raise ref.Failure(f'duplicate frame entry for tick {tick}')
        seen_ticks.add(tick)
        ref_rel = entry.get('reference_png')
        rec_rel = entry.get('recreation_png')
        if not isinstance(ref_rel, str) or not isinstance(rec_rel, str):
            raise ref.Failure(f'frame tick {tick} requires string reference_png and recreation_png')
        ref_path = (base / ref_rel).resolve(strict=True)
        rec_path = (base / rec_rel).resolve(strict=True)
        for label, img_path in (('reference_png', ref_path), ('recreation_png', rec_path)):
            if not img_path.is_file():
                raise ref.Failure(f'frame tick {tick} {label} is not a regular file: {img_path}')
            if img_path.stat().st_size > MAX_FRAME_BYTES:
                raise ref.Failure(f'frame tick {tick} {label} exceeds 64 MiB')
        with Image.open(ref_path) as ref_im, Image.open(rec_path) as rec_im:
            if not all(1 <= axis <= MAX_FRAME_AXIS for axis in ref_im.size):
                raise ref.Failure(f'frame tick {tick} reference_png extent exceeds {MAX_FRAME_AXIS}')
            if not all(1 <= axis <= MAX_FRAME_AXIS for axis in rec_im.size):
                raise ref.Failure(f'frame tick {tick} recreation_png extent exceeds {MAX_FRAME_AXIS}')
            if ref_im.size != rec_im.size:
                raise ref.Failure(
                    f'frame tick {tick} extent mismatch: {ref_im.size} vs {rec_im.size}; no rescaling performed'
                )
            extent = list(ref_im.size)
        sim_tick = entry.get('sim_tick')
        if sim_tick is not None and not _is_nonneg_int(sim_tick):
            raise ref.Failure(f'frame tick {tick} sim_tick must be a non-negative integer or null')
        ref_clock = _validate_frame_clock(
            entry.get('reference_frame_clock'), f'frame tick {tick} reference_frame_clock', ref)
        rec_clock = _validate_frame_clock(
            entry.get('recreation_frame_clock'), f'frame tick {tick} recreation_frame_clock', ref)
        ref_sha = ref.digest(ref_path)
        rec_sha = ref.digest(rec_path)
        alignment = None
        if ref_clock is not None or rec_clock is not None:
            from replay import frame_alignment
            captures = {
                'reference': {'frame_clock': ref_clock},
                'recreation': {'frame_clock': rec_clock},
            }
            hashes = {'reference': ref_sha, 'recreation': rec_sha}
            try:
                alignment = frame_alignment(captures, hashes)
            except ValueError as error:
                raise ref.Failure(f'frame tick {tick} invalid frame_clock: {error}') from error
        validated.append({
            'tick': tick,
            'reference_png': ref_path,
            'recreation_png': rec_path,
            'reference_sha256': ref_sha,
            'recreation_sha256': rec_sha,
            'extent': extent,
            'sim_tick': sim_tick,
            'frame_alignment': alignment,
        })
    validated.sort(key=lambda item: item['tick'])
    return resolved, sha256, validated


def _render_frames(frames, target, ref):
    from PIL import Image, ImageChops
    from replay import image_difference

    results = []
    matching = 0
    differing = 0
    for item in frames:
        tick = item['tick']
        ref_path, rec_path, extent = item['reference_png'], item['recreation_png'], item['extent']
        metrics = image_difference(ref_path, rec_path, extent)
        ref_sha = item['reference_sha256']
        rec_sha = item['recreation_sha256']
        alignment = item['frame_alignment']

        side_name = f'tick-{tick}-side-by-side.png'
        diff_name = f'tick-{tick}-diff.png'
        overlay_name = f'tick-{tick}-overlay.png'
        with Image.open(ref_path) as ref_im, Image.open(rec_path) as rec_im:
            ref_rgb, rec_rgb = ref_im.convert('RGB'), rec_im.convert('RGB')
            ImageChops.difference(ref_rgb, rec_rgb).save(target / diff_name)
            ImageChops.add(ref_rgb, rec_rgb, scale=2, offset=0).save(target / overlay_name)
            width, height = ref_rgb.size
            side = Image.new('RGB', (width * 2, height))
            side.paste(ref_rgb, (0, 0))
            side.paste(rec_rgb, (width, 0))
            side.save(target / side_name)

        if metrics['equal']:
            matching += 1
        else:
            differing += 1
        results.append({
            'tick': tick,
            'extent': extent,
            'sim_tick': item['sim_tick'],
            'reference_sha256': ref_sha,
            'recreation_sha256': rec_sha,
            'frame_alignment': alignment,
            'side_by_side_png': side_name,
            'diff_png': diff_name,
            'overlay_png': overlay_name,
            **metrics,
        })
    return results, matching, differing


def _render_html(result):
    e = html.escape
    status_badge = (
        '<span class="badge ok">IDENTICAL</span>'
        if result['identical']
        else '<span class="badge bad">DIVERGED</span>'
    )
    summary = (
        f'<p>{status_badge} schema=<code>{e(result["schema"])}</code> '
        f'total={result["total_ticks"]} compared={result["ticks_compared"]} '
        f'matching={result["matching_ticks"]} diverging={result["diverging_ticks"]} '
        f'truncated={str(result["truncated"]).lower()} '
        f'frames={result["frames_compared"]} (match={result["frames_matching"]}, diff={result["frames_differing"]}) '
        f'original_client_verified={str(result["original_client_verified"]).lower()}</p>'
    )
    header_section = ''
    if result['header_diffs']:
        rows = ''.join(
            f'<tr><td>{e(d["field"])}</td><td><pre>{e(d["left"])}</pre></td><td><pre>{e(d["right"])}</pre></td></tr>'
            for d in result['header_diffs']
        )
        header_section = (
            '<h2>Header Differences</h2>'
            '<table><thead><tr><th>Field</th><th>Left</th><th>Right</th></tr></thead>'
            f'<tbody>{rows}</tbody></table>'
        )
    frames_by_tick = {frame['tick']: frame for frame in result['frames']}
    tick_rows = []
    for row in result['rows']:
        cls = 'ok' if row['status'] == 'match' else 'bad'
        diffs_html = '<br>'.join(
            f'<code>{e(d["field"])}</code>: {e(d["left"])} &ne; {e(d["right"])}'
            for d in row['diffs']
        )
        frame = frames_by_tick.get(row['tick'])
        frame_html = ''
        if frame is not None:
            fcls = 'ok' if frame['equal'] else 'bad'
            align = ''
            if frame['frame_alignment'] is not None:
                align = f' align={e(frame["frame_alignment"]["status"])}'
            sim = f' sim_tick={frame["sim_tick"]}' if frame['sim_tick'] is not None else ''
            frame_html = (
                f'<div class="frame"><span class="badge {fcls}">'
                f'{"FRAME MATCH" if frame["equal"] else "FRAME DIFF"}</span> '
                f'{frame["changed_pixels"]}/{frame["compared_pixels"]} px{sim}{align}'
                f'<div class="imgs">'
                f'<figure><figcaption>Side by side</figcaption><img src="{e(frame["side_by_side_png"])}"></figure>'
                f'<figure><figcaption>Diff</figcaption><img src="{e(frame["diff_png"])}"></figure>'
                f'<figure><figcaption>Overlay</figcaption><img src="{e(frame["overlay_png"])}"></figure>'
                f'</div></div>'
            )
        tick_rows.append(
            f'<tr class="{cls}">'
            f'<td>{row["tick"]}</td>'
            f'<td><span class="badge {cls}">{e(row["status"])}</span></td>'
            f'<td><pre>{e("" if row["left"] is None else row["left"])}</pre></td>'
            f'<td><pre>{e("" if row["right"] is None else row["right"])}</pre></td>'
            f'<td>{diffs_html}{frame_html}</td>'
            '</tr>'
        )
    extra_frames = [f for f in result['frames'] if f['tick'] not in {r['tick'] for r in result['rows']}]
    extra_html = ''
    if extra_frames:
        cards = []
        for frame in extra_frames:
            fcls = 'ok' if frame['equal'] else 'bad'
            cards.append(
                f'<section><h3>Tick {frame["tick"]} <span class="badge {fcls}">'
                f'{"MATCH" if frame["equal"] else "DIFF"}</span> '
                f'({frame["changed_pixels"]}/{frame["compared_pixels"]} px)</h3>'
                f'<div class="imgs">'
                f'<figure><figcaption>Side by side</figcaption><img src="{e(frame["side_by_side_png"])}"></figure>'
                f'<figure><figcaption>Diff</figcaption><img src="{e(frame["diff_png"])}"></figure>'
                f'<figure><figcaption>Overlay</figcaption><img src="{e(frame["overlay_png"])}"></figure>'
                f'</div></section>'
            )
        extra_html = '<h2>Additional Frame Comparisons</h2>' + ''.join(cards)

    provenance_html = '<pre>' + e(json.dumps(result['provenance'], indent=2)) + '</pre>'
    return (
        '<!doctype html><meta charset="utf-8"><title>Tick-by-tick comparison</title>'
        '<style>'
        'body{font-family:system-ui;background:#17191c;color:#eee;margin:24px}'
        'table{border-collapse:collapse;width:100%;margin:16px 0}'
        'th,td{border:1px solid #383c44;padding:6px 8px;vertical-align:top;text-align:left}'
        'th{background:#23272e}'
        'pre{margin:0;white-space:pre-wrap;word-break:break-word;font-size:12px}'
        '.badge{display:inline-block;padding:2px 6px;border-radius:4px;font-size:12px;font-weight:600}'
        '.badge.ok{background:#1e5631;color:#d4f8df}'
        '.badge.bad{background:#7a1f1f;color:#ffdada}'
        '.imgs{display:flex;gap:8px;flex-wrap:wrap;margin-top:6px}'
        'figure{margin:0;flex:1 1 28%;min-width:160px}'
        'img{width:100%;height:auto;image-rendering:pixelated}'
        '</style>'
        '<h1>Tick-by-tick comparison</h1>'
        f'{summary}{header_section}'
        '<h2>Ticks</h2>'
        '<table><thead><tr><th>Tick</th><th>Status</th><th>Left</th><th>Right</th><th>Diffs / Frames</th></tr></thead>'
        f'<tbody>{"".join(tick_rows)}</tbody></table>'
        f'{extra_html}'
        '<h2>Provenance</h2>'
        f'{provenance_html}'
    )


def format_text(result):
    verdict = 'IDENTICAL' if result['identical'] else 'DIVERGED'
    lines = [
        f'{verdict} (schema={result["schema"]}, original_client_verified={str(result["original_client_verified"]).lower()})',
        (
            f'ticks: total={result["total_ticks"]} compared={result["ticks_compared"]} '
            f'matching={result["matching_ticks"]} diverging={result["diverging_ticks"]} '
            f'truncated={str(result["truncated"]).lower()}'
        ),
        (
            f'frames: compared={result["frames_compared"]} matching={result["frames_matching"]} '
            f'differing={result["frames_differing"]}'
        ),
    ]
    if result['first_diverging_tick'] is not None:
        lines.append(f'first_diverging_tick: {result["first_diverging_tick"]}')
    elif result['first_divergence'] is not None:
        lines.append(f'first_divergence: header {result["first_divergence"]["field"]}')
    for diff in result['header_diffs']:
        lines.append(f'header diff {diff["field"]}: {diff["left"]} != {diff["right"]}')
    for row in result['rows']:
        line = f'tick {row["tick"]}: {row["status"]}'
        if row['diffs']:
            detail = '; '.join(f'{d["field"]}: {d["left"]} != {d["right"]}' for d in row['diffs'])
            line += f' ({detail})'
        lines.append(line)
    lines.append(f'report: {result["report"]}')
    return '\n'.join(lines)


def compare_ticks(args, ref):
    max_ticks = args.max_ticks
    if type(max_ticks) is not int or max_ticks < 1 or max_ticks > HARD_MAX_TICKS:
        raise ref.Failure(f'--max-ticks must be an integer in 1..={HARD_MAX_TICKS}')

    has_sbs = args.side_by_side_json is not None
    has_left = args.left is not None
    has_right = args.right is not None
    if has_sbs and (has_left or has_right):
        raise ref.Failure('pass either --side-by-side-json OR --left and --right, not both')
    if not has_sbs and not (has_left and has_right):
        raise ref.Failure('pass either --side-by-side-json OR both --left and --right')

    target = Path(args.output).resolve()
    if target.exists():
        raise ref.Failure('tick-compare output exists; choose a new directory')

    if has_sbs:
        data = _load_side_by_side(args.side_by_side_json, max_ticks, args.only_diffs, ref)
    else:
        data = _compare_manifests(args.left, args.right, max_ticks, args.only_diffs, ref)

    frames_input = None
    frames_meta = None
    if args.frames is not None:
        resolved_frames, frames_sha, frames_input = _load_frames_manifest(args.frames, ref)
        frames_meta = {'path': str(resolved_frames), 'sha256': frames_sha}

    target.mkdir(parents=True, mode=0o700)
    frame_results = []
    frames_matching = 0
    frames_differing = 0
    if frames_input is not None:
        frame_results, frames_matching, frames_differing = _render_frames(frames_input, target, ref)
        data['provenance']['frames_manifest'] = frames_meta

    identical = data['identical'] and frames_differing == 0
    result = {
        'schema': data['schema'],
        'identical': identical,
        'original_client_verified': False,
        'provenance': data['provenance'],
        'header_diffs': data['header_diffs'],
        'first_divergence': data['first_divergence'],
        'first_diverging_tick': data['first_diverging_tick'],
        'total_ticks': data['total_ticks'],
        'ticks_compared': data['ticks_compared'],
        'matching_ticks': data['matching_ticks'],
        'diverging_ticks': data['diverging_ticks'],
        'truncated': data['truncated'],
        'frames_compared': len(frame_results),
        'frames_matching': frames_matching,
        'frames_differing': frames_differing,
        'frames': frame_results,
        'pixel_policy': ref.PIXEL_POLICY,
        'output_dir': str(target),
        'report': str(target / 'index.html'),
        'receipt': str(target / 'tick-comparison.json'),
        'rows': data['rows'],
    }
    ref.write_json(target / 'tick-comparison.json', result)
    (target / 'index.html').write_text(_render_html(result))
    return result
