"""Side-by-side tick-by-tick state and paired-frame comparison report generator."""
import hashlib
import html
import json
import math
from pathlib import Path
import re
import struct

DEFAULT_MAX_TICKS = 1024
HARD_MAX_TICKS = 100_000
MAX_INPUT_BYTES = 64 << 20
MAX_FRAME_BYTES = 64 << 20
MAX_FRAME_AXIS = 4096
MAX_FRAMES = 1024
MAX_PROBE_SAMPLES = 256
MAX_PROBE_UNITS = 256
MAX_PROBE_LINES = 7500
MAX_OBSERVATION_BYTES = 16 << 20
SHA256_RE = re.compile(r'^[0-9a-f]{64}$')
NONCE_RE = re.compile(r'^[A-Za-z0-9_-]{1,40}$')
VALID_STATUSES = ('match', 'diverge', 'left_only', 'right_only')
UNIT_INDEX_RE = re.compile(r'(?:^|\.)units?\[(\d+)\](?:\.|$)')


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


KNOWN_ORDER_FAMILIES = {
    852018: 'harvest',  # 0xd0032 harvest
    852021: 'harvest',  # 0xd0035 autoharvestgold
    852022: 'harvest',  # 0xd0036 autoharvestlumber
    852165: 'unroot',   # 0xd00c5 root
    852166: 'unroot',   # 0xd00c6 unroot
    851990: 'patrol',   # 0xd0016 patrol
    851991: 'patrol',   # 0xd0017 patrol active-leg sub-order
}


def _classify_order_family(left_text, right_text):
    for text in (left_text, right_text):
        num = _parse_numeric_scalar(text)
        if type(num) is int and num in KNOWN_ORDER_FAMILIES:
            return KNOWN_ORDER_FAMILIES[num]
    return 'other'


def _classify_field(field):
    lower = field.lower()
    leaf = lower.rsplit('.', 1)[-1]
    if leaf in ('presence', 'record'):
        return 'presence'
    if leaf in ('x', 'y', 'x_bits', 'y_bits', 'dest', 'target') or '.dest[' in lower:
        return 'position'
    if leaf in ('face', 'face_bits', 'facing'):
        return 'facing'
    if leaf in (
        'life', 'life_bits', 'max_life', 'max_life_bits',
        'mana', 'mana_bits', 'max_mana', 'max_mana_bits', 'dead',
    ):
        return 'vitals'
    if leaf in ('order', 'moving', 'paused', 'hidden', 'shown'):
        return 'orders'
    if 'rng' in lower or 'primary_word' in lower or 'secondary_word' in lower:
        return 'rng'
    if 'combat' in lower or 'damage' in lower or 'weapon' in lower or 'attack' in lower:
        return 'combat'
    if 'timer' in lower or 'game_time' in lower:
        return 'timers'
    if any(tok in lower for tok in ('script', 'native', 'call', 'gate', 'event[')):
        return 'script'
    return 'other'


def _parse_numeric_scalar(text):
    if not isinstance(text, str):
        return None
    stripped = text.strip()
    if stripped in ('', 'true', 'false', 'null', '<missing>', 'present', 'absent'):
        return None
    try:
        value = json.loads(stripped)
    except (json.JSONDecodeError, ValueError):
        return None
    if type(value) in (int, float) and math.isfinite(value):
        return value
    return None


def _numeric_delta(left_text, right_text):
    left_num = _parse_numeric_scalar(left_text)
    right_num = _parse_numeric_scalar(right_text)
    if left_num is None or right_num is None:
        return None
    delta = right_num - left_num
    if isinstance(delta, float) and not math.isfinite(delta):
        return None
    return delta


def _extract_entity(field, left_state=None, right_state=None):
    match = UNIT_INDEX_RE.search(field)
    if not match:
        return None
    idx = int(match.group(1))
    for state in (left_state, right_state):
        if isinstance(state, dict) and isinstance(state.get('units'), list) and idx < len(state['units']):
            unit = state['units'][idx]
            if isinstance(unit, dict):
                rawcode = unit.get('rawcode')
                handle = unit.get('handle')
                owner = unit.get('owner')
                if isinstance(rawcode, str) and handle is not None:
                    return f'{rawcode}#{handle}'
                if isinstance(rawcode, str) and owner is not None:
                    return f'{rawcode}@p{owner}[{idx}]'
                if isinstance(rawcode, str):
                    return f'{rawcode}[{idx}]'
    return f'unit[{idx}]'


def _is_minor_float_diff(field, left_text, right_text):
    leaf = field.lower().rsplit('.', 1)[-1]
    if leaf.endswith('_bits'):
        return True
    delta = _numeric_delta(left_text, right_text)
    if delta is None:
        return False
    return isinstance(delta, float) and abs(delta) <= 1e-3


def _build_divergence_summary(header_diffs, rows, first_divergence, left_ticks=None, right_ticks=None):
    by_category = {}
    earliest_by_category = {}
    by_order_family = {}
    earliest_by_order_family = {}
    first_material = None
    for diff in header_diffs:
        cat = _classify_field(diff['field'])
        by_category[cat] = by_category.get(cat, 0) + 1
        if cat not in earliest_by_category:
            earliest_by_category[cat] = {
                'tick': None,
                'entity': None,
                'field': diff['field'],
                'left': diff['left'],
                'right': diff['right'],
                'delta': _numeric_delta(diff['left'], diff['right']),
            }
        if first_material is None and not _is_minor_float_diff(diff['field'], diff['left'], diff['right']):
            first_material = {
                'tick': None,
                'category': cat,
                'entity': None,
                'field': diff['field'],
                'left': diff['left'],
                'right': diff['right'],
                'delta': _numeric_delta(diff['left'], diff['right']),
            }
    for row in rows:
        tick = row['tick']
        l_state = left_ticks[tick]['state'] if left_ticks is not None and tick in left_ticks else None
        r_state = right_ticks[tick]['state'] if right_ticks is not None and tick in right_ticks else None
        for diff in row['diffs']:
            cat = _classify_field(diff['field'])
            by_category[cat] = by_category.get(cat, 0) + 1
            delta = _numeric_delta(diff['left'], diff['right'])
            minor = _is_minor_float_diff(diff['field'], diff['left'], diff['right'])
            entity = _extract_entity(diff['field'], l_state, r_state)
            if cat not in earliest_by_category or (earliest_by_category[cat].get('_minor') and not minor):
                earliest_by_category[cat] = {
                    'tick': tick,
                    'entity': entity,
                    'field': diff['field'],
                    'left': diff['left'],
                    'right': diff['right'],
                    'delta': delta,
                    '_minor': minor,
                }
            if diff['field'].lower().rsplit('.', 1)[-1] == 'order':
                family = _classify_order_family(diff['left'], diff['right'])
                by_order_family[family] = by_order_family.get(family, 0) + 1
                if family not in earliest_by_order_family:
                    earliest_by_order_family[family] = {
                        'tick': tick,
                        'entity': entity,
                        'field': diff['field'],
                        'left': diff['left'],
                        'right': diff['right'],
                        'delta': delta,
                    }
            if first_material is None and not minor:
                first_material = {
                    'tick': tick,
                    'category': cat,
                    'entity': entity,
                    'field': diff['field'],
                    'left': diff['left'],
                    'right': diff['right'],
                    'delta': delta,
                }
    cleaned_earliest = {
        cat: {k: v for k, v in entry.items() if k != '_minor'}
        for cat, entry in sorted(earliest_by_category.items())
    }
    if first_divergence is None:
        return {
            'first_tick': None,
            'first_category': None,
            'first_entity': None,
            'first_field': None,
            'first_left': None,
            'first_right': None,
            'first_delta': None,
            'first_material': None,
            'earliest_by_category': {},
            'by_category': dict(sorted(by_category.items())),
            'by_order_family': dict(sorted(by_order_family.items())),
            'earliest_by_order_family': dict(sorted(earliest_by_order_family.items())),
        }
    tick = first_divergence.get('tick')
    left_state = left_ticks[tick]['state'] if left_ticks is not None and tick in left_ticks else None
    right_state = right_ticks[tick]['state'] if right_ticks is not None and tick in right_ticks else None
    return {
        'first_tick': tick,
        'first_category': _classify_field(first_divergence['field']),
        'first_entity': _extract_entity(first_divergence['field'], left_state, right_state),
        'first_field': first_divergence['field'],
        'first_left': first_divergence['left'],
        'first_right': first_divergence['right'],
        'first_delta': _numeric_delta(first_divergence['left'], first_divergence['right']),
        'first_material': first_material,
        'earliest_by_category': cleaned_earliest,
        'by_category': dict(sorted(by_category.items())),
        'by_order_family': dict(sorted(by_order_family.items())),
        'earliest_by_order_family': dict(sorted(earliest_by_order_family.items())),
    }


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

    all_rows = rows
    if only_diffs:
        rows = [row for row in all_rows if row['status'] != 'match']
    truncated = doc['truncated']
    if len(rows) > max_ticks:
        rows = rows[:max_ticks]
        truncated = True

    overall_identical = (
        identical
        and not header_diffs
        and doc['diverging_ticks'] == 0
        and all(row['status'] == 'match' for row in all_rows)
    )
    provenance = {
        'mode': 'side-by-side-json',
        'side_by_side_json': {'path': str(resolved), 'sha256': sha256},
        'caller_provenance': doc.get('provenance'),
        'note': 'Imported side-by-side tick comparison; does not independently attest original-client execution.',
    }
    divergence_summary = _build_divergence_summary(header_diffs, all_rows, first_divergence)
    return {
        'schema': schema,
        'identical': overall_identical,
        'header_diffs': header_diffs,
        'first_divergence': first_divergence,
        'first_diverging_tick': first_diverging_tick,
        'divergence_summary': divergence_summary,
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
    divergence_summary = _build_divergence_summary(
        header_diffs, rows, first_divergence, left['ticks'], right['ticks'])
    return {
        'schema': left['schema'],
        'identical': not header_diffs and diverging_ticks == 0,
        'header_diffs': header_diffs,
        'first_divergence': first_divergence,
        'first_diverging_tick': first_diverging_tick,
        'divergence_summary': divergence_summary,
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
    div_section = ''
    div_summary = result.get('divergence_summary')
    if isinstance(div_summary, dict) and div_summary.get('first_field') is not None:
        cat_badges = ' '.join(
            f'<span class="badge cat">{e(cat)}: {count}</span>'
            for cat, count in div_summary.get('by_category', {}).items()
        )
        order_fam_html = ''
        by_order_fam = div_summary.get('by_order_family') or {}
        if by_order_fam:
            fam_badges = ' '.join(
                f'<span class="badge cat">order.{e(fam)}: {count}</span>'
                for fam, count in by_order_fam.items()
            )
            order_fam_html = f'<div>{fam_badges}</div>'
        tick_label = 'header' if div_summary['first_tick'] is None else f'tick {div_summary["first_tick"]}'
        entity_part = f' entity=<code>{e(div_summary["first_entity"])}</code>' if div_summary.get('first_entity') else ''
        delta_part = f' delta=<code>{e(str(div_summary["first_delta"]))}</code>' if div_summary.get('first_delta') is not None else ''
        mat_html = ''
        mat = div_summary.get('first_material')
        if isinstance(mat, dict) and (mat.get('field') != div_summary.get('first_field') or mat.get('tick') != div_summary.get('first_tick')):
            m_tick = 'header' if mat['tick'] is None else f'tick {mat["tick"]}'
            m_ent = f' entity=<code>{e(mat["entity"])}</code>' if mat.get('entity') else ''
            m_delta = f' delta=<code>{e(str(mat["delta"]))}</code>' if mat.get('delta') is not None else ''
            mat_html = (
                f'<div><strong>First Material (&gt;1e-3 / discrete, {e(m_tick)})</strong> '
                f'<span class="badge bad">{e(mat.get("category") or "other")}</span>'
                f'{m_ent} field=<code>{e(mat["field"])}</code>: '
                f'<code>{e(str(mat.get("left")))}</code> &ne; <code>{e(str(mat.get("right")))}</code>{m_delta}</div>'
            )
        earliest_rows = ''
        earliest = div_summary.get('earliest_by_category') or {}
        if earliest:
            item_list = []
            for cat, info in earliest.items():
                when = 'header' if info['tick'] is None else f'tick {info["tick"]}'
                ent = f' <code>{e(info["entity"])}</code>' if info.get('entity') else ''
                dlt = f' (&Delta;={e(str(info["delta"]))})' if info.get('delta') is not None else ''
                item_list.append(
                    f'<li><span class="badge cat">{e(cat)}</span> {e(when)}{ent} '
                    f'<code>{e(info["field"])}</code>: <code>{e(str(info["left"]))}</code> &ne; '
                    f'<code>{e(str(info["right"]))}</code>{dlt}</li>'
                )
            earliest_rows = f'<ul>{"".join(item_list)}</ul>'
        div_section = (
            '<section class="callout">'
            f'<strong>First Divergence ({e(tick_label)})</strong> '
            f'<span class="badge bad">{e(div_summary.get("first_category") or "other")}</span>'
            f'{entity_part} field=<code>{e(div_summary["first_field"])}</code>: '
            f'<code>{e(str(div_summary.get("first_left")))}</code> &ne; '
            f'<code>{e(str(div_summary.get("first_right")))}</code>{delta_part}'
            f'{mat_html}<div>{cat_badges}</div>{order_fam_html}{earliest_rows}'
            '</section>'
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
        diff_parts = []
        for d in row['diffs']:
            delta = _numeric_delta(d['left'], d['right'])
            delta_tag = f' <span class="delta">(&Delta;={e(str(delta))})</span>' if delta is not None else ''
            cat = _classify_field(d['field'])
            diff_parts.append(
                f'<span class="badge cat">{e(cat)}</span> '
                f'<code>{e(d["field"])}</code>: {e(d["left"])} &ne; {e(d["right"])}{delta_tag}'
            )
        diffs_html = '<br>'.join(diff_parts)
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
        '.badge.cat{background:#2d3646;color:#c9dcf7;margin-right:4px}'
        '.callout{background:#241c1d;border:1px solid #7a1f1f;border-radius:6px;padding:10px 12px;margin:12px 0}'
        '.delta{color:#f5c26b;font-size:12px}'
        '.imgs{display:flex;gap:8px;flex-wrap:wrap;margin-top:6px}'
        'figure{margin:0;flex:1 1 28%;min-width:160px}'
        'img{width:100%;height:auto;image-rendering:pixelated}'
        '</style>'
        '<h1>Tick-by-tick comparison</h1>'
        f'{summary}{div_section}{header_section}'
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
    div_summary = result.get('divergence_summary')
    if isinstance(div_summary, dict) and div_summary.get('first_field') is not None:
        entity = f' entity={div_summary["first_entity"]}' if div_summary.get('first_entity') else ''
        delta = f' delta={div_summary["first_delta"]}' if div_summary.get('first_delta') is not None else ''
        lines.append(
            f'first_divergence_detail: category={div_summary["first_category"]}{entity} '
            f'field={div_summary["first_field"]} left={div_summary["first_left"]} '
            f'right={div_summary["first_right"]}{delta}'
        )
        mat = div_summary.get('first_material')
        if isinstance(mat, dict):
            m_ent = f' entity={mat["entity"]}' if mat.get('entity') else ''
            m_delta = f' delta={mat["delta"]}' if mat.get('delta') is not None else ''
            lines.append(
                f'first_material_divergence: tick={mat["tick"]} category={mat["category"]}{m_ent} '
                f'field={mat["field"]} left={mat["left"]} right={mat["right"]}{m_delta}'
            )
        by_order_fam = div_summary.get('by_order_family') or {}
        if by_order_fam:
            fam_text = ' '.join(f'{fam}={count}' for fam, count in by_order_fam.items())
            lines.append(f'order_families: {fam_text}')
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
        'divergence_summary': data['divergence_summary'],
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


def _canonical_json_bytes(value):
    return (json.dumps(value, sort_keys=True, separators=(',', ':')) + '\n').encode('utf-8')


def _sha256_bytes(data):
    return hashlib.sha256(data).hexdigest()


def _jass_int(value):
    return '(-2147483647 - 1)' if value == -(2**31) else str(value)


def _jass_real(value):
    text = f'{float(value):.6f}'.rstrip('0')
    if text.endswith('.'):
        text += '0'
    return text


def _validate_probe_plan(plan, ref):
    if not isinstance(plan, dict):
        raise ref.Failure('tick probe plan must be a JSON object')
    expected_keys = {'version', 'nonce', 'period_s', 'samples', 'max_units', 'include_rng_probe', 'seed'}
    if set(plan) != expected_keys:
        raise ref.Failure(
            'tick probe plan requires exact fields: version, nonce, period_s, samples, max_units, include_rng_probe, seed'
        )
    if type(plan['version']) is not int or plan['version'] != 1:
        raise ref.Failure('tick probe plan requires version 1')
    nonce = plan['nonce']
    if not isinstance(nonce, str) or not NONCE_RE.fullmatch(nonce):
        raise ref.Failure('tick probe nonce must be 1..40 safe ASCII characters')
    period_s = plan['period_s']
    if type(period_s) not in (int, float) or not math.isfinite(period_s) or not (0.01 <= float(period_s) <= 10.0):
        raise ref.Failure('tick probe period_s must be a finite number in 0.01..=10.0')
    samples = plan['samples']
    if type(samples) is not int or not (1 <= samples <= MAX_PROBE_SAMPLES):
        raise ref.Failure(f'tick probe samples must be an integer in 1..={MAX_PROBE_SAMPLES}')
    max_units = plan['max_units']
    if type(max_units) is not int or not (1 <= max_units <= MAX_PROBE_UNITS):
        raise ref.Failure(f'tick probe max_units must be an integer in 1..={MAX_PROBE_UNITS}')
    if samples * (max_units + 2) > MAX_PROBE_LINES:
        raise ref.Failure(
            f'tick probe samples * (max_units + 2) exceeds JASS array line budget {MAX_PROBE_LINES}'
        )
    if type(plan['include_rng_probe']) is not bool:
        raise ref.Failure('tick probe include_rng_probe must be a boolean')
    seed = plan['seed']
    if seed is not None and (type(seed) is not int or not (-(2**31) <= seed < 2**31)):
        raise ref.Failure('tick probe seed must be null or signed i32')
    return plan


def _build_probe_jass(plan):
    key = _sha256_bytes(_canonical_json_bytes(plan))
    globals_source = (
        '    timer PCXTickTimer = null\n'
        '    integer PCXTickSample = 0\n'
        '    integer PCXTickLineCount = 0\n'
        '    string array PCXTickLines\n'
        '    boolean PCXTickUnsupported = false\n'
    )
    lines = [
        'function PCXTickBool takes boolean value returns string',
        '    if value then',
        '        return "1"',
        '    endif',
        '    return "0"',
        'endfunction',
        '',
        'function PCXTickF32Bits takes real value returns integer',
        '    local integer sign = 0',
        '    local integer exponent = 150',
        '    if value != value then',
        '        set PCXTickUnsupported = true',
        '        return 0',
        '    endif',
        '    if value < 0.0 then',
        '        set sign = -2147483647 - 1',
        '        set value = -value',
        '    elseif value <= 0.0 then',
        '        return 0',
        '    endif',
        '    loop',
        '        exitwhen value < I2R(16777216) or exponent >= 254',
        '        set value = value * 0.5',
        '        set exponent = exponent + 1',
        '    endloop',
        '    loop',
        '        exitwhen value >= I2R(8388608) or exponent <= 1',
        '        set value = value * I2R(2)',
        '        set exponent = exponent - 1',
        '    endloop',
        '    if not (value >= I2R(8388608) and value < I2R(16777216)) then',
        '        set PCXTickUnsupported = true',
        '        return 0',
        '    endif',
        '    return sign + exponent * 8388608 + R2I(value) - 8388608',
        'endfunction',
        '',
        'function PCXTickPush takes string row returns nothing',
        f'    if PCXTickLineCount < {MAX_PROBE_LINES} then',
        '        set PCXTickLines[PCXTickLineCount] = row',
        '        set PCXTickLineCount = PCXTickLineCount + 1',
        '    endif',
        'endfunction',
        '',
        'function PCXTickProbeFlush takes nothing returns nothing',
        '    local integer i = 0',
        '    call PreloadGenClear()',
        '    call PreloadGenStart()',
        f'    call Preload("PCX_TICK1 {key} begin {plan["samples"]}")',
        '    if PCXTickUnsupported then',
        f'        call Preload("PCX_TICK1 {key} unsupported")',
        '    endif',
        '    loop',
        '        exitwhen i >= PCXTickLineCount',
        f'        call Preload("PCX_TICK1 {key} " + PCXTickLines[i])',
        '        set i = i + 1',
        '    endloop',
        f'    call Preload("PCX_TICK1 {key} end {plan["samples"]}")',
        f'    call PreloadGenEnd("PCX-TICK-{plan["nonce"]}.txt")',
        'endfunction',
        '',
        'function PCXTickProbeSample takes nothing returns nothing',
        '    local group g = CreateGroup()',
        '    local unit u = null',
        '    local integer count = 0',
        '    local integer rng_val = 0',
        '    local string header = "T " + I2S(PCXTickSample)',
    ]
    if plan['include_rng_probe']:
        lines += [
            '    set rng_val = GetRandomInt(-2147483647, 2147483647)',
            '    set header = header + " R " + I2S(rng_val)',
        ]
    else:
        lines.append('    set header = header + " R -"')
    lines += [
        '    call PCXTickPush(header)',
        '    call GroupEnumUnitsInRect(g, GetWorldBounds(), null)',
        '    loop',
        '        set u = FirstOfGroup(g)',
        f'        exitwhen u == null or count >= {plan["max_units"]}',
        '        call GroupRemoveUnit(g, u)',
        '        call PCXTickPush("U " + I2S(PCXTickSample) + " " + I2S(GetUnitTypeId(u)) + " " + I2S(GetPlayerId(GetOwningPlayer(u))) + " " + I2S(PCXTickF32Bits(GetUnitX(u))) + " " + I2S(PCXTickF32Bits(GetUnitY(u))) + " " + I2S(PCXTickF32Bits(GetUnitFacing(u))) + " " + I2S(PCXTickF32Bits(GetUnitState(u, UNIT_STATE_LIFE))) + " " + I2S(PCXTickF32Bits(GetUnitState(u, UNIT_STATE_MAX_LIFE))) + " " + I2S(PCXTickF32Bits(GetUnitState(u, UNIT_STATE_MANA))) + " " + I2S(PCXTickF32Bits(GetUnitState(u, UNIT_STATE_MAX_MANA))) + " " + I2S(GetUnitCurrentOrder(u)) + " " + PCXTickBool(IsUnitPaused(u)) + " " + PCXTickBool(IsUnitHidden(u)))',
        '        set count = count + 1',
        '    endloop',
        '    call DestroyGroup(g)',
        '    set g = null',
        '    set PCXTickSample = PCXTickSample + 1',
        f'    if PCXTickSample >= {plan["samples"]} then',
        '        call DestroyTimer(PCXTickTimer)',
        '        set PCXTickTimer = null',
        '        call PCXTickProbeFlush()',
        '    endif',
        'endfunction',
        '',
        'function PCXTickProbeStart takes nothing returns nothing',
        '    set PCXTickSample = 0',
        '    set PCXTickLineCount = 0',
        '    set PCXTickUnsupported = false',
    ]
    if plan['seed'] is not None:
        lines.append(f'    call SetRandomSeed({_jass_int(plan["seed"])})')
    lines += [
        '    set PCXTickTimer = CreateTimer()',
        f'    call TimerStart(PCXTickTimer, {_jass_real(plan["period_s"])}, true, function PCXTickProbeSample)',
        'endfunction',
        '',
    ]
    functions = '\n'.join(lines)
    script = 'globals\n' + globals_source + 'endglobals\n\n' + functions
    return globals_source, functions, script


def _probe_manifest(plan, files):
    return {
        'version': 1,
        'scope': 'periodic_jass_tick_snapshot',
        'scenario_sha256': _sha256_bytes(_canonical_json_bytes(plan)),
        'files': {name: _sha256_bytes(data) for name, data in files.items()},
        'entrypoint': 'PCXTickProbeStart',
        'output_name': f'PCX-TICK-{plan["nonce"]}.txt',
        'deterministic_parity_verified': False,
    }


def _decode_i32_token(token, label, ref):
    if not re.fullmatch(r'0|-?[1-9][0-9]{0,9}', token):
        raise ref.Failure(f'noncanonical i32 for {label}: {token!r}')
    value = int(token)
    if not (-(2**31) <= value < 2**31):
        raise ref.Failure(f'i32 out of range for {label}: {value}')
    return value


def _i32_bits_to_f32(bits_i32):
    unsigned = bits_i32 & 0xffffffff
    value = struct.unpack('>f', struct.pack('>I', unsigned))[0]
    if value == 0.0:
        value = 0.0
    return value, f'0x{unsigned:08x}'


def _i32_to_rawcode(rawcode_i32):
    raw = struct.pack('>I', rawcode_i32 & 0xffffffff)
    if all(32 <= b < 127 for b in raw):
        return raw.decode('ascii')
    return f'0x{rawcode_i32 & 0xffffffff:08x}'


def tick_probe_plan(args, ref):
    _, _, plan = _load_json_strict(args.scenario, 'tick probe scenario', ref)
    plan = _validate_probe_plan(plan, ref)
    target = Path(args.output).resolve()
    roots = [ref.HERE.parents[1] / '.scratch', Path('/tmp')]
    if not any(target.is_relative_to(base.resolve()) and target != base.resolve() for base in roots):
        raise ref.Failure('tick probe artifacts must stay in local .scratch or /tmp')
    if target.exists():
        raise ref.Failure('tick probe output exists; choose a new directory')
    globals_source, functions, script = _build_probe_jass(plan)
    files = {
        'scenario.json': _canonical_json_bytes(plan),
        'tick-probe-globals.j': globals_source.encode('utf-8'),
        'tick-probe-functions.j': functions.encode('utf-8'),
        'tick-probe.j': script.encode('utf-8'),
    }
    manifest = _probe_manifest(plan, files)
    target.mkdir(parents=True, mode=0o700)
    for name, data in files.items():
        (target / name).write_bytes(data)
    ref.write_json(target / 'probe.json', manifest)
    return {'probe': str(target), **manifest}


def tick_probe_parse(args, ref):
    probe_dir = Path(args.probe).resolve(strict=True)
    if not probe_dir.is_dir():
        raise ref.Failure(f'probe directory not found: {probe_dir}')
    _, _, plan = _load_json_strict(probe_dir / 'scenario.json', 'probe scenario', ref)
    plan = _validate_probe_plan(plan, ref)
    _, manifest_sha, manifest = _load_json_strict(probe_dir / 'probe.json', 'probe manifest', ref)
    globals_source, functions, script = _build_probe_jass(plan)
    expected = {
        'scenario.json': _canonical_json_bytes(plan),
        'tick-probe-globals.j': globals_source.encode('utf-8'),
        'tick-probe-functions.j': functions.encode('utf-8'),
        'tick-probe.j': script.encode('utf-8'),
    }
    if manifest != _probe_manifest(plan, expected):
        raise ref.Failure('tick probe manifest does not match scenario')
    for name, data in expected.items():
        item_path = probe_dir / name
        if not item_path.is_file() or item_path.read_bytes() != data:
            raise ref.Failure(f'tick probe file changed: {name}')

    obs_path = Path(args.observation).resolve(strict=True)
    if not obs_path.is_file():
        raise ref.Failure(f'observation must be a regular file: {obs_path}')
    if obs_path.stat().st_size > MAX_OBSERVATION_BYTES:
        raise ref.Failure(f'observation exceeds {MAX_OBSERVATION_BYTES // (1 << 20)} MiB bound')
    raw = obs_path.read_bytes()
    obs_sha = _sha256_bytes(raw)
    try:
        text = raw.decode('utf-8')
    except UnicodeDecodeError as error:
        raise ref.Failure(f'observation is not valid UTF-8: {error}') from error

    output_path = Path(args.output).resolve()
    if output_path.exists():
        raise ref.Failure('tick-probe-parse output file exists; choose a new path')

    key = _sha256_bytes(_canonical_json_bytes(plan))
    rows = [match.group(1).split() for match in re.finditer(r'PCX_TICK1 ([^"\r\n]*)', text)]
    if not rows:
        raise ref.Failure('observation contains no PCX_TICK1 records')
    if [key, 'unsupported'] in rows:
        raise ref.Failure('observation encountered an unsupported binary32 float class')
    expected_begin = [key, 'begin', str(plan['samples'])]
    expected_end = [key, 'end', str(plan['samples'])]
    if len(rows) < 2 or rows[0] != expected_begin or rows[-1] != expected_end:
        raise ref.Failure('missing, foreign, or incomplete PCX_TICK1 begin/end envelope')

    samples_map = {}
    for row in rows[1:-1]:
        if len(row) < 3 or row[0] != key:
            raise ref.Failure(f'malformed or foreign PCX_TICK1 row: {row!r}')
        kind = row[1]
        if kind == 'T':
            if len(row) != 5 or row[3] != 'R':
                raise ref.Failure(f'malformed PCX_TICK1 tick header: {row!r}')
            sample_idx = _decode_i32_token(row[2], 'sample', ref)
            if sample_idx < 0 or sample_idx >= plan['samples']:
                raise ref.Failure(f'sample index out of range: {sample_idx}')
            if sample_idx in samples_map:
                raise ref.Failure(f'duplicate sample index: {sample_idx}')
            rng_token = row[4]
            if plan['include_rng_probe']:
                rng_val = _decode_i32_token(rng_token, 'rng_probe', ref)
            else:
                if rng_token != '-':
                    raise ref.Failure(f'unexpected rng_probe value when disabled: {rng_token!r}')
                rng_val = None
            samples_map[sample_idx] = {'rng_probe': rng_val, 'units': []}
        elif kind == 'U':
            if len(row) != 15:
                raise ref.Failure(f'malformed PCX_TICK1 unit row (expected 15 tokens, got {len(row)})')
            sample_idx = _decode_i32_token(row[2], 'unit sample', ref)
            if sample_idx not in samples_map:
                raise ref.Failure(f'unit row references unseen sample {sample_idx}')
            rawcode = _i32_to_rawcode(_decode_i32_token(row[3], 'rawcode', ref))
            owner = _decode_i32_token(row[4], 'owner', ref)
            x, x_bits = _i32_bits_to_f32(_decode_i32_token(row[5], 'x_bits', ref))
            y, y_bits = _i32_bits_to_f32(_decode_i32_token(row[6], 'y_bits', ref))
            face, face_bits = _i32_bits_to_f32(_decode_i32_token(row[7], 'face_bits', ref))
            life, life_bits = _i32_bits_to_f32(_decode_i32_token(row[8], 'life_bits', ref))
            max_life, max_life_bits = _i32_bits_to_f32(_decode_i32_token(row[9], 'max_life_bits', ref))
            mana, mana_bits = _i32_bits_to_f32(_decode_i32_token(row[10], 'mana_bits', ref))
            max_mana, max_mana_bits = _i32_bits_to_f32(_decode_i32_token(row[11], 'max_mana_bits', ref))
            order = _decode_i32_token(row[12], 'order', ref)
            if row[13] not in ('0', '1') or row[14] not in ('0', '1'):
                raise ref.Failure(f'invalid paused/hidden boolean flags: {row[13]!r}, {row[14]!r}')
            samples_map[sample_idx]['units'].append({
                'rawcode': rawcode,
                'owner': owner,
                'x': x,
                'y': y,
                'x_bits': x_bits,
                'y_bits': y_bits,
                'face': face,
                'face_bits': face_bits,
                'life': life,
                'life_bits': life_bits,
                'max_life': max_life,
                'max_life_bits': max_life_bits,
                'mana': mana,
                'mana_bits': mana_bits,
                'max_mana': max_mana,
                'max_mana_bits': max_mana_bits,
                'order': order,
                'paused': row[13] == '1',
                'hidden': row[14] == '1',
            })
        else:
            raise ref.Failure(f'unknown PCX_TICK1 record kind {kind!r}')

    if sorted(samples_map) != list(range(plan['samples'])):
        raise ref.Failure(
            f'incomplete sample sequence: expected 0..{plan["samples"] - 1}, got {sorted(samples_map)}'
        )

    ticks = []
    for sample_idx in range(plan['samples']):
        entry = samples_map[sample_idx]
        units = sorted(
            entry['units'],
            key=lambda u: (
                u['rawcode'], u['owner'], u['x_bits'], u['y_bits'],
                u['face_bits'], u['life_bits'], u['mana_bits'], u['order'],
            ),
        )
        rng_label = f' rng={entry["rng_probe"]}' if entry['rng_probe'] is not None else ''
        ticks.append({
            'tick': sample_idx,
            'summary': f't={sample_idx * float(plan["period_s"]):.3f}s units={len(units)}{rng_label}',
            'state': {
                'rng_probe': entry['rng_probe'],
                'unit_count': len(units),
                'units': units,
            },
        })

    manifest_doc = {
        'schema': 'wc3-tick-snapshot-v1',
        'provenance': {
            'source': args.label or 'tick-probe-parse',
            'probe_dir': str(probe_dir),
            'probe_manifest_sha256': manifest_sha,
            'observation_path': str(obs_path),
            'observation_sha256': obs_sha,
        },
        'header': {
            'nonce': plan['nonce'],
            'period_s': float(plan['period_s']),
            'samples': plan['samples'],
            'max_units': plan['max_units'],
            'include_rng_probe': plan['include_rng_probe'],
            'seed': plan['seed'],
        },
        'ticks': ticks,
    }
    output_path.parent.mkdir(parents=True, exist_ok=True)
    ref.write_json(output_path, manifest_doc)
    return {
        'manifest': str(output_path),
        'schema': 'wc3-tick-snapshot-v1',
        'samples': len(ticks),
        'observation_sha256': obs_sha,
        'max_observed_units': max((t['state']['unit_count'] for t in ticks), default=0),
    }
