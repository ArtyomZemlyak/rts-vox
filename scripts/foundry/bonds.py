"""Intra-frame mechanical bonding, contact pin selection and retention tuning.

Operates strictly on existing occupied cells without generating occupancy.
Outputs match the body.json frame schema and Rust Joints/retention invariants.
"""

from collections import defaultdict
from collections.abc import Mapping
import re

from assembly_bake import patches

_NAME_RE = re.compile(r"^[a-zA-Z0-9._-]{1,64}$")
_MAX_NAMES = 255
_MAX_DRIVE = 8
_MAX_PINS = 4096
_MAX_RETENTION = 64
_MAX_PADS = 16
_MAX_FACES = 64
_RETAG_MAX_CELLS = 4
_RETAG_MAX_SHARE = 4
_RETAG_MAX_PASSES = 16


def _check(ok, message):
    if not ok:
        raise ValueError(message)


def _decode_cid(cid, nx, ny):
    z, rem = divmod(cid, nx * ny)
    y, x = divmod(rem, nx)
    return (x, y, z)


def _validate_frame(f):
    size = getattr(f, "size", None)
    _check(
        isinstance(size, (tuple, list))
        and len(size) == 3
        and all(type(n) is int and 0 < n <= 255 for n in size),
        f"invalid frame size {size!r}",
    )
    size = (size[0], size[1], size[2])

    base = getattr(f, "base", None)
    _check(
        isinstance(base, str) and bool(_NAME_RE.fullmatch(base)),
        f"invalid base member name {base!r}",
    )

    raw_names = getattr(f, "names", None)
    _check(
        isinstance(raw_names, (list, tuple)) and 1 <= len(raw_names) <= _MAX_NAMES,
        "invalid frame member names list",
    )
    names = list(raw_names)
    _check(names[0] == base, f"frame names must start with base {base!r}, got {names[0]!r}")
    name_to_id = {}
    for idx, name in enumerate(names):
        _check(
            isinstance(name, str) and bool(_NAME_RE.fullmatch(name)),
            f"invalid member name {name!r}",
        )
        _check(name not in name_to_id, f"duplicate member name {name!r}")
        name_to_id[name] = idx

    raw_drive = getattr(f, "drive", ())
    _check(
        isinstance(raw_drive, (list, tuple)) and len(raw_drive) <= _MAX_DRIVE,
        "invalid or excessive drive list",
    )
    drive = []
    seen_drive = set()
    for name in raw_drive:
        _check(isinstance(name, str) and name in name_to_id, f"unknown drive member {name!r}")
        _check(name not in seen_drive, f"duplicate drive member {name!r}")
        seen_drive.add(name)
        drive.append(name)

    release = getattr(f, "release", None)
    _check(type(release) is bool, f"invalid release flag {release!r}")

    raw_links = getattr(f, "links", ())
    _check(isinstance(raw_links, (list, tuple)), "frame links must be a sequence")
    links = []
    seen_pairs = set()
    for order_idx, item in enumerate(raw_links):
        _check(
            isinstance(item, (list, tuple)) and len(item) == 5,
            f"invalid link entry {item!r}",
        )
        parent, child, pads, faces, hold = item
        _check(
            isinstance(parent, str) and parent in name_to_id,
            f"unknown link parent {parent!r}",
        )
        _check(
            isinstance(child, str) and child in name_to_id,
            f"unknown link child {child!r}",
        )
        _check(parent != child, f"self-link on member {parent!r}")
        _check(
            type(pads) is int and 1 <= pads <= _MAX_PADS,
            f"invalid pads {pads!r} on link {parent!r} -> {child!r}",
        )
        _check(
            type(faces) is int and 1 <= faces <= _MAX_FACES,
            f"invalid faces {faces!r} on link {parent!r} -> {child!r}",
        )
        if hold is not None:
            _check(
                type(hold) is int and 1 <= hold <= 65535,
                f"invalid hold {hold!r} on link {parent!r} -> {child!r}",
            )
        pid = name_to_id[parent]
        cid = name_to_id[child]
        pair_key = (pid, cid) if pid < cid else (cid, pid)
        _check(
            pair_key not in seen_pairs,
            f"duplicate or reversed link between {parent!r} and {child!r}",
        )
        seen_pairs.add(pair_key)
        links.append((pid, cid, pads, faces, hold, order_idx))

    core = getattr(f, "core", None)
    if core is not None:
        _check(
            isinstance(core, (list, tuple))
            and len(core) == 4
            and all(type(v) is int for v in core)
            and core[3] > 0,
            f"invalid core bounds {core!r}",
        )
        core = (core[0], core[1], core[2], core[3])

    barrels = []
    raw_barrels = getattr(f, "barrels", ())
    if raw_barrels:
        _check(isinstance(raw_barrels, (list, tuple)), "invalid barrels sequence")
        for b in raw_barrels:
            _check(isinstance(b, (list, tuple)) and len(b) == 3, f"invalid barrel {b!r}")
            lo, hi, axis = b
            _check(
                isinstance(lo, (list, tuple))
                and len(lo) == 3
                and isinstance(hi, (list, tuple))
                and len(hi) == 3
                and all(type(v) is int for v in lo)
                and all(type(v) is int for v in hi)
                and type(axis) is int
                and axis in (0, 1, 2),
                f"invalid barrel specification {b!r}",
            )
            barrels.append((tuple(lo), tuple(hi)))

    return size, base, names, name_to_id, links, drive, release, core, barrels


def _ingest_cells(size, base, names, name_to_id, cells, labels):
    _check(isinstance(cells, Mapping) and len(cells) > 0, "cells must be a non-empty mapping")
    _check(isinstance(labels, Mapping), "labels must be a mapping")
    nx, ny, nz = size
    entries = []
    is_sorted = True
    prev_cid = -1
    get_label = labels.get

    for p, code in cells.items():
        _check(
            isinstance(p, tuple)
            and len(p) == 3
            and type(p[0]) is int
            and type(p[1]) is int
            and type(p[2]) is int,
            f"invalid cell coordinate {p!r}",
        )
        x, y, z = p
        _check(
            0 <= x < nx and 0 <= y < ny and 0 <= z < nz,
            f"cell {p} outside grid size {size}",
        )
        _check(
            type(code) is int and 1 <= code <= 255,
            f"invalid live cell code {code!r} at {p}",
        )
        name = get_label(p, base)
        mid = name_to_id.get(name)
        _check(mid is not None, f"unknown member label {name!r} at {p}")
        cid = (z * ny + y) * nx + x
        if cid <= prev_cid:
            is_sorted = False
        prev_cid = cid
        entries.append((cid, x, y, z, code & 0x0F, mid))

    if not is_sorted:
        entries.sort(key=lambda item: item[0])

    n = len(entries)
    live_cids = [0] * n
    xs = bytearray(n)
    ys = bytearray(n)
    zs = bytearray(n)
    roles = bytearray(n)
    owner = bytearray(n)
    counts = [0] * len(names)
    cid_to_idx = {}

    for i, (cid, x, y, z, role, mid) in enumerate(entries):
        live_cids[i] = cid
        xs[i] = x
        ys[i] = y
        zs[i] = z
        roles[i] = role
        owner[i] = mid
        counts[mid] += 1
        cid_to_idx[cid] = i

    empty = [names[i] for i, cnt in enumerate(counts) if cnt == 0]
    _check(
        not empty,
        f"empty declared member(s) with zero live cells: {', '.join(empty)}",
    )
    return live_cids, xs, ys, zs, roles, owner, cid_to_idx


def _protected_cells(xs, ys, zs, roles, core, barrels):
    protected = set()
    n = len(xs)
    has_core = core is not None
    if has_core:
        cx, cy, cz, cside = core
        cx1 = cx + cside
        cy1 = cy + cside
        cz1 = cz + cside
    for i in range(n):
        if roles[i] == 2:
            protected.add(i)
            continue
        x = xs[i]
        y = ys[i]
        z = zs[i]
        if has_core and cx <= x < cx1 and cy <= y < cy1 and cz <= z < cz1:
            protected.add(i)
            continue
        for lo, hi in barrels:
            if lo[0] <= x < hi[0] and lo[1] <= y < hi[1] and lo[2] <= z < hi[2]:
                protected.add(i)
                break
    return protected


def _build_components(size, live_cids, xs, ys, zs, owner, cid_to_idx):
    nx, ny, nz = size
    stride_z = nx * ny
    nx_m1 = nx - 1
    ny_m1 = ny - 1
    nz_m1 = nz - 1
    n = len(live_cids)

    comp_id = [-1] * n
    comp_owner = []
    comp_cells = []
    comp_anchor = []
    get_idx = cid_to_idx.get

    for start in range(n):
        if comp_id[start] != -1:
            continue
        cid_num = len(comp_owner)
        own = owner[start]
        comp_id[start] = cid_num
        stack = [start]
        cells_list = [start]
        anchor = live_cids[start]
        while stack:
            u = stack.pop()
            ucid = live_cids[u]
            x = xs[u]
            if x > 0:
                nb = get_idx(ucid - 1)
                if nb is not None and comp_id[nb] == -1 and owner[nb] == own:
                    comp_id[nb] = cid_num
                    stack.append(nb)
                    cells_list.append(nb)
            if x < nx_m1:
                nb = get_idx(ucid + 1)
                if nb is not None and comp_id[nb] == -1 and owner[nb] == own:
                    comp_id[nb] = cid_num
                    stack.append(nb)
                    cells_list.append(nb)
            y = ys[u]
            if y > 0:
                nb = get_idx(ucid - nx)
                if nb is not None and comp_id[nb] == -1 and owner[nb] == own:
                    comp_id[nb] = cid_num
                    stack.append(nb)
                    cells_list.append(nb)
            if y < ny_m1:
                nb = get_idx(ucid + nx)
                if nb is not None and comp_id[nb] == -1 and owner[nb] == own:
                    comp_id[nb] = cid_num
                    stack.append(nb)
                    cells_list.append(nb)
            z = zs[u]
            if z > 0:
                nb = get_idx(ucid - stride_z)
                if nb is not None and comp_id[nb] == -1 and owner[nb] == own:
                    comp_id[nb] = cid_num
                    stack.append(nb)
                    cells_list.append(nb)
            if z < nz_m1:
                nb = get_idx(ucid + stride_z)
                if nb is not None and comp_id[nb] == -1 and owner[nb] == own:
                    comp_id[nb] = cid_num
                    stack.append(nb)
                    cells_list.append(nb)
        comp_owner.append(own)
        comp_cells.append(cells_list)
        comp_anchor.append(anchor)

    num_comps = len(comp_owner)
    comp_air_faces = [6 * len(cl) for cl in comp_cells]
    adj_faces = defaultdict(list)

    for u in range(n):
        cu = comp_id[u]
        ucid = live_cids[u]
        x = xs[u]
        y = ys[u]
        z = zs[u]
        if x < nx_m1:
            nb = get_idx(ucid + 1)
            if nb is not None:
                cv = comp_id[nb]
                comp_air_faces[cu] -= 1
                comp_air_faces[cv] -= 1
                if cu != cv:
                    key = (cu, cv) if cu < cv else (cv, cu)
                    adj_faces[key].append(((x, y, z), 0))
        if y < ny_m1:
            nb = get_idx(ucid + nx)
            if nb is not None:
                cv = comp_id[nb]
                comp_air_faces[cu] -= 1
                comp_air_faces[cv] -= 1
                if cu != cv:
                    key = (cu, cv) if cu < cv else (cv, cu)
                    adj_faces[key].append(((x, y, z), 1))
        if z < nz_m1:
            nb = get_idx(ucid + stride_z)
            if nb is not None:
                cv = comp_id[nb]
                comp_air_faces[cu] -= 1
                comp_air_faces[cv] -= 1
                if cu != cv:
                    key = (cu, cv) if cu < cv else (cv, cu)
                    adj_faces[key].append(((x, y, z), 2))

    comp_neighbors = [[] for _ in range(num_comps)]
    for cu, cv in adj_faces:
        comp_neighbors[cu].append(cv)
        comp_neighbors[cv].append(cu)
    for nbs in comp_neighbors:
        nbs.sort()

    return comp_id, comp_owner, comp_cells, comp_anchor, comp_air_faces, adj_faces, comp_neighbors


def _find_root_component(comp_owner, comp_cells, comp_anchor, roles, xs, ys, zs, core):
    base_comps = [c for c, own in enumerate(comp_owner) if own == 0]
    _check(bool(base_comps), "base member has no components")
    if len(base_comps) == 1:
        return base_comps[0]

    def score(c):
        core_box_hits = 0
        core_role_hits = 0
        if core is not None:
            cx, cy, cz, side = core
            cx1, cy1, cz1 = cx + side, cy + side, cz + side
            for idx in comp_cells[c]:
                if roles[idx] == 2:
                    core_role_hits += 1
                if cx <= xs[idx] < cx1 and cy <= ys[idx] < cy1 and cz <= zs[idx] < cz1:
                    core_box_hits += 1
        else:
            for idx in comp_cells[c]:
                if roles[idx] == 2:
                    core_role_hits += 1
        return (core_box_hits, core_role_hits, len(comp_cells[c]), -comp_anchor[c])

    return max(base_comps, key=score)


def _check_occupancy_connected(size, names, root_comp, comp_owner, comp_cells, comp_anchor, comp_neighbors):
    num_comps = len(comp_owner)
    reached = {root_comp}
    stack = [root_comp]
    while stack:
        u = stack.pop()
        for v in comp_neighbors[u]:
            if v not in reached:
                reached.add(v)
                stack.append(v)
    if len(reached) == num_comps:
        return

    nx, ny, _ = size
    visited = set(reached)
    islands = []
    for c in range(num_comps):
        if c in visited:
            continue
        blob = [c]
        visited.add(c)
        q = [c]
        while q:
            u = q.pop()
            for v in comp_neighbors[u]:
                if v not in visited:
                    visited.add(v)
                    blob.append(v)
                    q.append(v)
        by_member = defaultdict(int)
        anchor = min(comp_anchor[x] for x in blob)
        total = 0
        for x in blob:
            cnt = len(comp_cells[x])
            by_member[names[comp_owner[x]]] += cnt
            total += cnt
        pt = _decode_cid(anchor, nx, ny)
        members_desc = ", ".join(f"{k}:{v}" for k, v in sorted(by_member.items()))
        islands.append(f"island({total} cells at {pt}, members={{{members_desc}}})")

    raise ValueError(
        f"physically disconnected occupancy from base {names[0]!r}: "
        + "; ".join(islands)
    )


def _declared_reachable(root_comp, comp_owner, comp_neighbors, declared_pair_ids):
    reached = {root_comp}
    stack = [root_comp]
    while stack:
        u = stack.pop()
        ou = comp_owner[u]
        for v in comp_neighbors[u]:
            if v in reached:
                continue
            ov = comp_owner[v]
            pair = (ou, ov) if ou < ov else (ov, ou)
            if pair in declared_pair_ids:
                reached.add(v)
                stack.append(v)
    return reached


def _retag_tiny_unsupported(
    size,
    names,
    live_cids,
    xs,
    ys,
    zs,
    roles,
    owner,
    cid_to_idx,
    core,
    protected,
    declared_pair_ids,
    graph,
):
    comp_id, comp_owner, comp_cells, comp_anchor, comp_air_faces, adj_faces, comp_neighbors = graph
    root_comp = _find_root_component(comp_owner, comp_cells, comp_anchor, roles, xs, ys, zs, core)

    for _ in range(_RETAG_MAX_PASSES):
        dec_reach = _declared_reachable(root_comp, comp_owner, comp_neighbors, declared_pair_ids)
        if len(dec_reach) == len(comp_owner):
            break

        member_total = [0] * len(names)
        member_has_reachable = [False] * len(names)
        for c, cl in enumerate(comp_cells):
            own = comp_owner[c]
            member_total[own] += len(cl)
            if c in dec_reach:
                member_has_reachable[own] = True

        changed = False
        for c in range(len(comp_owner)):
            if c in dec_reach:
                continue
            cl = comp_cells[c]
            c_size = len(cl)
            if c_size > _RETAG_MAX_CELLS:
                continue
            own = comp_owner[c]
            if not member_has_reachable[own]:
                continue
            if c_size * _RETAG_MAX_SHARE >= member_total[own]:
                continue
            if any(idx in protected for idx in cl):
                continue

            reach_nbs = [nb for nb in comp_neighbors[c] if nb in dec_reach]
            if not reach_nbs:
                continue

            def nb_key(nb):
                edge = (c, nb) if c < nb else (nb, c)
                return (
                    len(adj_faces[edge]),
                    int(comp_owner[nb] == 0),
                    len(comp_cells[nb]),
                    -comp_owner[nb],
                    -comp_anchor[nb],
                )

            target_nb = max(reach_nbs, key=nb_key)
            new_owner = comp_owner[target_nb]
            for idx in cl:
                owner[idx] = new_owner
            member_total[own] -= c_size
            member_total[new_owner] += c_size
            changed = True

        if not changed:
            break

        graph = _build_components(size, live_cids, xs, ys, zs, owner, cid_to_idx)
        comp_id, comp_owner, comp_cells, comp_anchor, comp_air_faces, adj_faces, comp_neighbors = graph
        root_comp = _find_root_component(comp_owner, comp_cells, comp_anchor, roles, xs, ys, zs, core)

    return graph, root_comp


def _child_stud_cid(face, child_id, owner, cid_to_idx, nx, stride_z):
    (x, y, z), axis = face
    lo_cid = x + y * nx + z * stride_z
    lo_idx = cid_to_idx[lo_cid]
    if owner[lo_idx] == child_id:
        return lo_cid
    if axis == 0:
        return lo_cid + 1
    if axis == 1:
        return lo_cid + nx
    return lo_cid + stride_z


def _seam_child_studs(seam_pins, child_id, owner, cid_to_idx, nx, stride_z):
    return {
        _child_stud_cid(face, child_id, owner, cid_to_idx, nx, stride_z)
        for face in seam_pins
    }


def _select_patch(candidates, req_pads, req_faces, min_pins=1):
    avail = len(candidates)
    _check(
        avail >= min_pins,
        f"only {avail} real contact faces available, need at least {min_pins}",
    )
    target_pads = min(req_pads, _MAX_PADS, avail)
    target_width = min(req_faces, _MAX_FACES, avail // target_pads)
    if target_pads * target_width >= min_pins:
        return patches(candidates, target_pads, target_width)

    for p in range(min(req_pads, _MAX_PADS, avail), 0, -1):
        max_w = min(_MAX_FACES, avail // p)
        if p * max_w >= min_pins:
            need_w = (min_pins + p - 1) // p
            w = min(max_w, max(req_faces, need_w))
            return patches(candidates, p, w)

    p = min(_MAX_PADS, (min_pins + _MAX_FACES - 1) // _MAX_FACES)
    w = min(_MAX_FACES, (min_pins + p - 1) // p)
    _check(
        p * w <= avail and p * w >= min_pins,
        f"cannot place {min_pins} pins from {avail} real faces within pad limits",
    )
    return patches(candidates, p, w)


def _select_link_pins(
    parent_name,
    child_name,
    pairs,
    adj_faces,
    owner,
    cid_to_idx,
    child_id,
    req_pads,
    req_faces,
    req_hold,
    avoid_studs,
    strict_avoid,
    nx,
    stride_z,
):
    raw_lists = []
    clean_lists = []
    for p_comp, c_comp in pairs:
        edge = (p_comp, c_comp) if p_comp < c_comp else (c_comp, p_comp)
        raw = adj_faces[edge]
        raw_lists.append(raw)
        if avoid_studs:
            clean = [
                face
                for face in raw
                if _child_stud_cid(face, child_id, owner, cid_to_idx, nx, stride_z)
                not in avoid_studs
            ]
            clean_lists.append(clean)
        else:
            clean_lists.append(raw)

    total_raw = sum(len(r) for r in raw_lists)
    if req_hold is not None:
        _check(
            req_hold <= total_raw,
            f"link {parent_name!r} -> {child_name!r}: requested hold {req_hold} exceeds "
            f"{total_raw} real contact faces",
        )

    min_total = req_hold if req_hold is not None else len(pairs)
    all_clean_ok = all(len(c) >= 1 for c in clean_lists) and sum(len(c) for c in clean_lists) >= min_total

    if all_clean_ok:
        chosen_lists = clean_lists
    elif strict_avoid:
        raise ValueError(
            f"link {parent_name!r} -> {child_name!r}: cannot satisfy hold={req_hold} "
            f"without ambiguous multi-role child stud overlap on {child_name!r}"
        )
    else:
        chosen_lists = [c if c else r for c, r in zip(clean_lists, raw_lists)]

    k = len(pairs)
    if k == 1:
        budget = req_pads * req_faces
        if req_hold is not None:
            _check(
                req_hold <= budget,
                f"link {parent_name!r} -> {child_name!r}: requested hold {req_hold} exceeds "
                f"link pin budget {req_pads}x{req_faces}={budget}",
            )
        min_pins = req_hold if req_hold is not None else 1
        selected = _select_patch(chosen_lists[0], req_pads, req_faces, min_pins=min_pins)
        return selected, [(pairs[0], selected)]

    # Multi-island allocation: every touching component pair receives real pins.
    if req_pads >= k:
        base_pads = req_pads // k
        extra = req_pads % k
        pair_pads = [base_pads] * k
        if extra:
            ranked_indices = sorted(
                range(k),
                key=lambda i: (-len(chosen_lists[i]), i),
            )
            for idx in ranked_indices[:extra]:
                pair_pads[idx] += 1
        pair_faces = [req_faces] * k
    else:
        target_total = max(k, req_pads * req_faces)
        per_pair = min(req_faces, max(1, (target_total + k - 1) // k))
        pair_pads = [1] * k
        pair_faces = [per_pair] * k

    per_pair_sel = []
    for i in range(k):
        sel = _select_patch(chosen_lists[i], pair_pads[i], pair_faces[i], min_pins=1)
        per_pair_sel.append(sel)

    total_sel = sum(len(s) for s in per_pair_sel)
    if req_hold is not None and total_sel < req_hold:
        max_budget = max(req_pads * req_faces, k)
        _check(
            req_hold <= max_budget,
            f"link {parent_name!r} -> {child_name!r}: requested hold {req_hold} exceeds "
            f"link pin budget {max_budget}",
        )
        need = req_hold - total_sel
        spare_order = sorted(
            range(k),
            key=lambda i: (-(len(chosen_lists[i]) - len(per_pair_sel[i])), i),
        )
        for i in spare_order:
            if need <= 0:
                break
            spare = len(chosen_lists[i]) - len(per_pair_sel[i])
            if spare <= 0:
                continue
            add = min(spare, need)
            target = len(per_pair_sel[i]) + add
            new_sel = _select_patch(chosen_lists[i], pair_pads[i], max(pair_faces[i], target), min_pins=target)
            gained = len(new_sel) - len(per_pair_sel[i])
            if gained > 0:
                per_pair_sel[i] = new_sel
                need -= gained

    all_selected = []
    paired_out = []
    for pair, sel in zip(pairs, per_pair_sel):
        all_selected.extend(sel)
        paired_out.append((pair, sel))

    if req_hold is not None:
        _check(
            len(all_selected) >= req_hold,
            f"link {parent_name!r} -> {child_name!r}: requested hold {req_hold} exceeds "
            f"{len(all_selected)} selected pins",
        )
    return all_selected, paired_out


def _compute_auto_hold(pins_count, child_vol, child_air_faces, support_seams, has_children):
    if pins_count <= 2:
        return 1
    eff_load = (child_vol / max(1, support_seams)) / pins_count
    exposure = child_air_faces / (6.0 * max(1, child_vol))

    mass_t = min(1.0, max(0.0, (eff_load - 4.0) / 24.0))
    mass_term = 0.28 + 0.30 * mass_t

    exp_t = min(1.0, max(0.0, (exposure - 0.25) / 0.40))
    exp_adj = -0.10 * exp_t

    hub_adj = -0.05 if has_children else 0.0
    ratio = min(0.58, max(0.22, mass_term + exp_adj + hub_adj))

    if pins_count == 3:
        return 2 if ratio >= 0.44 else 1

    max_safe = min(pins_count - 2, max(2, (pins_count * 5) // 8))
    raw = int(pins_count * ratio + 0.5)
    return max(2, min(max_safe, raw))


def _verify_assembly(
    size,
    xs,
    ys,
    zs,
    owner,
    cid_to_idx,
    names,
    pins,
    retention,
    drive,
    comp_id,
    comp_owner,
    root_comp,
):
    nx, ny, nz = size
    stride_z = nx * ny
    _check(len(pins) <= _MAX_PINS, f"pin count {len(pins)} exceeds limit {_MAX_PINS}")
    _check(
        len(retention) <= _MAX_RETENTION,
        f"retention rule count {len(retention)} exceeds limit {_MAX_RETENTION}",
    )

    if len(names) == 1:
        _check(not pins, "single-member frame cannot contain seam pins")
        _check(not retention, "single-member frame cannot contain retention rules")
        _check(len(comp_owner) == 1, "single-member frame has disconnected components")
        return

    seen_pins = set()
    pin_adj = defaultdict(set)
    pair_pins = defaultdict(list)

    for (x, y, z), axis in pins:
        _check(
            axis in (0, 1, 2) and 0 <= x < nx and 0 <= y < ny and 0 <= z < nz,
            f"pin out of bounds at {(x, y, z)} axis {axis}",
        )
        pin_key = (x, y, z, axis)
        _check(pin_key not in seen_pins, f"duplicate pin at {(x, y, z)} axis {axis}")
        seen_pins.add(pin_key)

        lo_cid = x + y * nx + z * stride_z
        lo_idx = cid_to_idx.get(lo_cid)
        _check(lo_idx is not None, f"pin lower endpoint {(x, y, z)} is not occupied")
        hi_x, hi_y, hi_z = x + (axis == 0), y + (axis == 1), z + (axis == 2)
        _check(hi_x < nx and hi_y < ny and hi_z < nz, f"pin upper endpoint out of bounds")
        hi_cid = lo_cid + (1 if axis == 0 else (nx if axis == 1 else stride_z))
        hi_idx = cid_to_idx.get(hi_cid)
        _check(hi_idx is not None, f"pin upper endpoint {(hi_x, hi_y, hi_z)} is not occupied")

        oa = owner[lo_idx]
        ob = owner[hi_idx]
        _check(oa != ob, f"pin at {(x, y, z)} axis {axis} bridges identical member {names[oa]!r}")

        ca = comp_id[lo_idx]
        cb = comp_id[hi_idx]
        pin_adj[ca].add(cb)
        pin_adj[cb].add(ca)
        pair_key = (oa, ob) if oa < ob else (ob, oa)
        pair_pins[pair_key].append((lo_cid, hi_cid, oa, ob))

    reached = {root_comp}
    stack = [root_comp]
    while stack:
        u = stack.pop()
        for v in pin_adj.get(u, ()):
            if v not in reached:
                reached.add(v)
                stack.append(v)
    _check(
        len(reached) == len(comp_owner),
        f"internal reachability check failed: reached {len(reached)}/{len(comp_owner)} components",
    )

    name_to_id = {name: i for i, name in enumerate(names)}
    seen_ret_pairs = set()
    claimed_studs = set()
    for parent_name, child_name, min_hold in retention:
        pid = name_to_id[parent_name]
        cid = name_to_id[child_name]
        _check(pid != cid, f"identical retention members {parent_name!r}")
        pair_key = (pid, cid) if pid < cid else (cid, pid)
        _check(
            pair_key not in seen_ret_pairs,
            f"duplicate or reversed retention pair {parent_name!r} -> {child_name!r}",
        )
        seen_ret_pairs.add(pair_key)
        edges = pair_pins.get(pair_key, ())
        _check(
            1 <= min_hold <= len(edges),
            f"invalid retention hold {min_hold} for {len(edges)} pins on {parent_name!r} -> {child_name!r}",
        )
        if min_hold > 1:
            studs = set()
            for lo_cid, hi_cid, oa, ob in edges:
                studs.add(lo_cid if oa == cid else hi_cid)
            for stud in studs:
                _check(
                    stud not in claimed_studs,
                    f"ambiguous multi-role stud at {_decode_cid(stud, nx, ny)} in {child_name!r}",
                )
                claimed_studs.add(stud)

    used_members = set(owner)
    for idx, name in enumerate(names):
        _check(idx in used_members, f"empty assembly member {name!r} after bonding")
    for name in drive:
        _check(name_to_id[name] in used_members, f"empty drive member {name!r}")


def bind(f, cells, labels):
    """Bind intra-frame owners, contact pins and retention rules for a single frame.

    Parameters
    ----------
    f : Frame
        Model root or motion segment defining size, base, names, links, drive, release.
    cells : Mapping[tuple[int, int, int], int]
        Live occupied cell coordinates mapped to non-zero byte codes.
    labels : Mapping[tuple[int, int, int], str]
        Candidate member name per live cell position.

    Returns
    -------
    dict
        Frame bonding payload with keys: owners, names, pins, retention, drive, release.
    """
    size, base, names, name_to_id, links, drive, release, core, barrels = _validate_frame(f)
    nx, ny, nz = size
    stride_z = nx * ny

    live_cids, xs, ys, zs, roles, owner, cid_to_idx = _ingest_cells(
        size, base, names, name_to_id, cells, labels
    )

    graph = _build_components(size, live_cids, xs, ys, zs, owner, cid_to_idx)
    comp_id, comp_owner, comp_cells, comp_anchor, comp_air_faces, adj_faces, comp_neighbors = graph
    root_comp = _find_root_component(comp_owner, comp_cells, comp_anchor, roles, xs, ys, zs, core)

    _check_occupancy_connected(
        size, names, root_comp, comp_owner, comp_cells, comp_anchor, comp_neighbors
    )

    if len(names) == 1:
        _verify_assembly(
            size,
            xs,
            ys,
            zs,
            owner,
            cid_to_idx,
            names,
            [],
            [],
            drive,
            comp_id,
            comp_owner,
            root_comp,
        )
        return {
            "owners": owner.hex(),
            "names": names,
            "pins": [],
            "retention": [],
            "drive": drive,
            "release": release,
        }

    declared_pair_ids = {
        (pid, cid) if pid < cid else (cid, pid) for pid, cid, _, _, _, _ in links
    }
    protected = _protected_cells(xs, ys, zs, roles, core, barrels)
    graph, root_comp = _retag_tiny_unsupported(
        size,
        names,
        live_cids,
        xs,
        ys,
        zs,
        roles,
        owner,
        cid_to_idx,
        core,
        protected,
        declared_pair_ids,
        graph,
    )
    comp_id, comp_owner, comp_cells, comp_anchor, comp_air_faces, adj_faces, comp_neighbors = graph

    # Map member pairs to all touching component pairs.
    member_pair_comps = defaultdict(list)
    for (cu, cv), faces_list in adj_faces.items():
        if not faces_list:
            continue
        ou = comp_owner[cu]
        ov = comp_owner[cv]
        if ou < ov:
            member_pair_comps[(ou, ov)].append((cu, cv))
        else:
            member_pair_comps[(ov, ou)].append((cv, cu))

    # Resolve touching component pairs per declared link.
    link_pairs = []
    child_has_touching_link = defaultdict(bool)
    for pid, cid, req_pads, req_faces, req_hold, order_idx in links:
        key = (pid, cid) if pid < cid else (cid, pid)
        raw_pairs = member_pair_comps.get(key, ())
        oriented = [
            (cu, cv) if pid < cid else (cv, cu)
            for cu, cv in raw_pairs
        ]
        oriented.sort(key=lambda pair: (comp_anchor[pair[1]], comp_anchor[pair[0]]))
        if oriented:
            child_has_touching_link[cid] = True
        link_pairs.append((pid, cid, req_pads, req_faces, req_hold, order_idx, oriented))

    active_links = []
    missing_link_prefs = {}
    for pid, cid, req_pads, req_faces, req_hold, order_idx, oriented in link_pairs:
        if not oriented:
            if req_hold is not None:
                raise ValueError(
                    f"declared link {names[pid]!r} -> {names[cid]!r} with explicit "
                    f"hold={req_hold} has no shared contact faces"
                )
            if child_has_touching_link[cid]:
                raise ValueError(
                    f"declared link {names[pid]!r} -> {names[cid]!r} has no shared contact faces"
                )
            if cid not in missing_link_prefs:
                missing_link_prefs[cid] = (req_pads, req_faces)
            continue
        total_faces = sum(
            len(adj_faces[(a, b) if a < b else (b, a)]) for a, b in oriented
        )
        active_links.append(
            (pid, cid, req_pads, req_faces, req_hold, order_idx, oriented, total_faces)
        )

    # Process explicit hold > 1 links first, then fewest available faces first,
    # so constrained seams claim disjoint child studs cleanly.
    active_links.sort(
        key=lambda item: (
            0 if (item[4] is not None and item[4] > 1) else 1,
            item[7],
            item[5],
        )
    )

    all_pins = set()
    pinned_comp_adj = defaultdict(set)
    hard_claimed_studs = defaultdict(set)
    soft_claimed_studs = defaultdict(set)
    seams = {}

    for pid, cid, req_pads, req_faces, req_hold, _, oriented, _ in active_links:
        strict = req_hold is not None and req_hold > 1
        avoid = hard_claimed_studs[cid] if strict else (hard_claimed_studs[cid] | soft_claimed_studs[cid])
        selected, paired_sel = _select_link_pins(
            names[pid],
            names[cid],
            oriented,
            adj_faces,
            owner,
            cid_to_idx,
            cid,
            req_pads,
            req_faces,
            req_hold,
            avoid,
            strict,
            nx,
            stride_z,
        )
        studs = _seam_child_studs(selected, cid, owner, cid_to_idx, nx, stride_z)
        if strict:
            overlap = studs & hard_claimed_studs[cid]
            if overlap:
                first_stud = _decode_cid(min(overlap), nx, ny)
                raise ValueError(
                    f"link {names[pid]!r} -> {names[cid]!r}: child stud {first_stud} "
                    f"overlaps another explicit retention rule on {names[cid]!r}"
                )
            hard_claimed_studs[cid].update(studs)
        elif req_hold is None:
            soft_claimed_studs[cid].update(studs)

        all_pins.update(selected)
        for (p_comp, c_comp), sel in paired_sel:
            if sel:
                pinned_comp_adj[p_comp].add(c_comp)
                pinned_comp_adj[c_comp].add(p_comp)

        pair_key = (pid, cid) if pid < cid else (cid, pid)
        seams[pair_key] = {
            "parent": pid,
            "child": cid,
            "pins": list(dict.fromkeys(selected)),
            "explicit_hold": req_hold,
            "bidirectional": False,
        }

    # Check reachability from root_comp through placed pins; authorize non-parent
    # fallback contacts ONLY for components that remain disconnected.
    depth = {root_comp: 0}
    bfs_q = [root_comp]
    head = 0
    while head < len(bfs_q):
        u = bfs_q[head]
        head += 1
        du = depth[u]
        for v in sorted(pinned_comp_adj.get(u, ())):
            if v not in depth:
                depth[v] = du + 1
                bfs_q.append(v)

    num_comps = len(comp_owner)
    while len(depth) < num_comps:
        best_edge = None
        best_score = None
        for u in sorted(depth):
            du = depth[u]
            ou = comp_owner[u]
            for v in comp_neighbors[u]:
                if v in depth:
                    continue
                edge = (u, v) if u < v else (v, u)
                face_count = len(adj_faces[edge])
                if face_count == 0:
                    continue
                ov = comp_owner[v]
                score = (
                    int(ou == 0),
                    face_count,
                    len(comp_cells[v]),
                    -du,
                    -ou,
                    -ov,
                    -comp_anchor[u],
                    -comp_anchor[v],
                )
                if best_score is None or score > best_score:
                    best_score = score
                    best_edge = (u, v)

        if best_edge is None:
            missing = []
            for c in range(num_comps):
                if c not in depth:
                    pt = _decode_cid(comp_anchor[c], nx, ny)
                    missing.append(
                        f"{names[comp_owner[c]]}({len(comp_cells[c])} cells at {pt})"
                    )
            raise ValueError(
                f"unable to connect components to base {base!r}: {', '.join(missing)}"
            )

        u, v = best_edge
        ou = comp_owner[u]
        ov = comp_owner[v]
        edge = (u, v) if u < v else (v, u)
        raw_faces = adj_faces[edge]
        avail = len(raw_faces)

        if ov in missing_link_prefs:
            fb_pads, fb_faces = missing_link_prefs[ov]
        else:
            fb_pads = 2 if avail >= 4 else 1
            fb_faces = min(4, max(1, avail // fb_pads))

        avoid = hard_claimed_studs[ov] | soft_claimed_studs[ov]
        clean_faces = [
            face
            for face in raw_faces
            if _child_stud_cid(face, ov, owner, cid_to_idx, nx, stride_z) not in avoid
        ]
        cand_faces = clean_faces if clean_faces else raw_faces
        selected = _select_patch(cand_faces, fb_pads, fb_faces, min_pins=1)
        all_pins.update(selected)
        pinned_comp_adj[u].add(v)
        pinned_comp_adj[v].add(u)
        soft_claimed_studs[ov].update(
            _seam_child_studs(selected, ov, owner, cid_to_idx, nx, stride_z)
        )

        pair_key = (ou, ov) if ou < ov else (ov, ou)
        if pair_key not in seams:
            seams[pair_key] = {
                "parent": ou,
                "child": ov,
                "pins": list(dict.fromkeys(selected)),
                "explicit_hold": None,
                "bidirectional": False,
            }
        else:
            entry = seams[pair_key]
            existing = set(entry["pins"])
            for face in selected:
                if face not in existing:
                    entry["pins"].append(face)
                    existing.add(face)
            if entry["parent"] != ou:
                entry["bidirectional"] = True

        depth[v] = depth[u] + 1
        expand_q = [v]
        eh = 0
        while eh < len(expand_q):
            cur = expand_q[eh]
            eh += 1
            dcur = depth[cur]
            for nxt in sorted(pinned_comp_adj.get(cur, ())):
                if nxt not in depth:
                    depth[nxt] = dcur + 1
                    expand_q.append(nxt)

    # Compute per-member geometry metrics for hold tuning.
    member_vol = [0] * len(names)
    member_air = [0] * len(names)
    for c, cl in enumerate(comp_cells):
        m = comp_owner[c]
        member_vol[m] += len(cl)
        member_air[m] += comp_air_faces[c]

    support_seams = [0] * len(names)
    has_children = [False] * len(names)
    for entry in seams.values():
        support_seams[entry["child"]] += 1
        has_children[entry["parent"]] = True

    # Build retention rules: explicit holds first, then tuned automatic holds,
    # strictly respecting Rust's 64-rule cap and disjoint child-stud invariant.
    final_claimed_studs = set()
    explicit_ret = []
    auto_candidates = []

    ordered_seams = sorted(seams.values(), key=lambda e: (e["parent"], e["child"]))
    for entry in ordered_seams:
        pid = entry["parent"]
        cid = entry["child"]
        seam_pins = entry["pins"]
        exp_hold = entry["explicit_hold"]
        studs = _seam_child_studs(seam_pins, cid, owner, cid_to_idx, nx, stride_z)

        if exp_hold is not None:
            _check(
                1 <= exp_hold <= len(seam_pins),
                f"link {names[pid]!r} -> {names[cid]!r}: hold {exp_hold} exceeds "
                f"{len(seam_pins)} pins",
            )
            if exp_hold > 1:
                overlap = studs & final_claimed_studs
                if overlap:
                    pt = _decode_cid(min(overlap), nx, ny)
                    raise ValueError(
                        f"link {names[pid]!r} -> {names[cid]!r}: child stud {pt} "
                        f"conflicts with another retention rule on {names[cid]!r}"
                    )
                final_claimed_studs.update(studs)
                explicit_ret.append((pid, cid, exp_hold))
        else:
            if entry["bidirectional"] or cid == 0:
                continue
            tuned = _compute_auto_hold(
                len(seam_pins),
                member_vol[cid],
                member_air[cid],
                max(1, support_seams[cid]),
                has_children[cid],
            )
            if tuned > 1:
                auto_candidates.append((len(seam_pins), member_vol[cid], pid, cid, tuned, studs))

    _check(
        len(explicit_ret) <= _MAX_RETENTION,
        f"explicit retention rule count {len(explicit_ret)} exceeds limit {_MAX_RETENTION}",
    )

    budget = _MAX_RETENTION - len(explicit_ret)
    if len(auto_candidates) > budget:
        auto_candidates.sort(key=lambda item: (-item[0], -item[1], item[2], item[3]))
    else:
        auto_candidates.sort(key=lambda item: (item[2], item[3]))

    auto_ret = []
    for _, _, pid, cid, tuned, studs in auto_candidates:
        if len(auto_ret) >= budget:
            break
        if studs & final_claimed_studs:
            continue
        final_claimed_studs.update(studs)
        auto_ret.append((pid, cid, tuned))

    combined_ret = sorted(explicit_ret + auto_ret, key=lambda item: (item[0], item[1]))
    retention = [[names[pid], names[cid], int(h)] for pid, cid, h in combined_ret]

    sorted_pins = sorted(all_pins, key=lambda item: (item[0][2], item[0][1], item[0][0], item[1]))

    _verify_assembly(
        size,
        xs,
        ys,
        zs,
        owner,
        cid_to_idx,
        names,
        sorted_pins,
        retention,
        drive,
        comp_id,
        comp_owner,
        root_comp,
    )

    return {
        "owners": owner.hex(),
        "names": names,
        "pins": [[[int(x), int(y), int(z)], int(axis)] for (x, y, z), axis in sorted_pins],
        "retention": retention,
        "drive": drive,
        "release": release,
    }
