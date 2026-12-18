"""Helpers for authoring local subassembly frames and integrating them into a root frame."""

from foundry.form import Frame, Model
from meridian import CORE

_DISALLOWED_ROLES = frozenset({2, 3})


def _check_offset(
    offset: tuple[int, int, int],
    module_size: tuple[int, int, int],
    target_size: tuple[int, int, int],
) -> tuple[int, int, int]:
    if not isinstance(offset, (tuple, list)) or len(offset) != 3:
        raise ValueError(f"offset must be a 3-int sequence, got {offset!r}")
    out: list[int] = []
    for axis, value in enumerate(offset):
        if isinstance(value, bool) or not isinstance(value, int):
            raise ValueError(f"offset[{axis}] must be int, got {value!r}")
        if value < 0 or value + module_size[axis] > target_size[axis]:
            raise ValueError(
                f"offset[{axis}]={value} with module size {module_size[axis]} "
                f"exceeds target size {target_size[axis]}"
            )
        out.append(value)
    return (out[0], out[1], out[2])


def module_at(
    target: Frame,
    name: str,
    size: tuple[int, int, int],
    *,
    drive: bool = False,
) -> Frame:
    """Create a standalone local Frame authored for later integration into target."""
    if not isinstance(target, Frame):
        raise TypeError(f"target must be a Frame, got {type(target).__name__}")
    module = Frame(
        size,
        index=0,
        mm=target.mm,
        split=0,
        base=name,
        release=True,
        attach=None,
        drive_base=drive,
    )
    if module.base in target.names:
        raise ValueError(f"member {module.base!r} already exists in target frame")
    for axis in range(3):
        if module.size[axis] > target.size[axis]:
            raise ValueError(
                f"module size[{axis}] ({module.size[axis]}) exceeds "
                f"target size[{axis}] ({target.size[axis]})"
            )
    return module


def integrate(
    target: Frame,
    module: Frame,
    offset: tuple[int, int, int] = (0, 0, 0),
    *,
    parent: str | None = None,
    pads: int = 2,
    faces: int = 4,
    hold: int | None = None,
) -> Frame:
    """Shift all solids, members, links, and barrels from module into target."""
    if not isinstance(target, Frame):
        raise TypeError(f"target must be a Frame, got {type(target).__name__}")
    if not isinstance(module, Frame):
        raise TypeError(f"module must be a Frame, got {type(module).__name__}")
    if module is target:
        raise ValueError("cannot integrate a frame into itself")
    if isinstance(module, Model):
        raise ValueError("cannot integrate a Model as a module; use module_at()")
    if module.index != 0 or module.attach is not None:
        raise ValueError("cannot integrate a motion segment frame")
    if isinstance(target, Model) and module in target.frames:
        raise ValueError("module is already registered as a motion frame in target")
    if module.mm != target.mm:
        raise ValueError(
            f"module mm ({module.mm}) does not match target mm ({target.mm})"
        )

    ox, oy, oz = _check_offset(offset, module.size, target.size)

    parent_name = target.base if parent is None else parent
    if not isinstance(parent_name, str) or parent_name not in target.names:
        raise ValueError(
            f"parent member {parent_name!r} is not registered in target frame"
        )

    module_members: set[str] = set()
    for member_name in module.names:
        if member_name in target.names:
            raise ValueError(f"member {member_name!r} already exists in target frame")
        if member_name in module_members:
            raise ValueError(f"duplicate member {member_name!r} in module")
        module_members.add(member_name)

    for lp_name, lc_name, _, _, _ in module.links:
        if lp_name not in module_members or lc_name not in module_members:
            raise ValueError(
                f"module link ({lp_name!r}, {lc_name!r}) references unknown member"
            )

    for (member_name, mat_id, role_id), _ in module.parts.items():
        if member_name not in module_members:
            raise ValueError(f"solid references unknown module member {member_name!r}")
        if mat_id == CORE or role_id == 2:
            raise ValueError(
                f"module {module.base!r} cannot contain CORE geometry in {member_name!r}"
            )
        if role_id in _DISALLOWED_ROLES:
            raise ValueError(
                f"module {module.base!r} cannot contain engine geometry in {member_name!r}"
            )

    shifted_barrels: list[tuple[tuple[int, int, int], tuple[int, int, int], int]] = []
    for lo, hi, axis in module.barrels:
        slo = (lo[0] + ox, lo[1] + oy, lo[2] + oz)
        shi = (hi[0] + ox, hi[1] + oy, hi[2] + oz)
        for axis_idx in range(3):
            if slo[axis_idx] < 0 or slo[axis_idx] >= shi[axis_idx] or shi[axis_idx] > target.size[axis_idx]:
                raise ValueError(
                    f"shifted barrel ({slo}, {shi}) out of target bounds {target.size}"
                )
        shifted_barrels.append((slo, shi, axis))

    saved_rigid = target.rigid
    saved_role = target.role
    try:
        target.member(
            module.base,
            parent=parent_name,
            pads=pads,
            faces=faces,
            hold=hold,
            drive=module.base in module.drive,
        )

        used_links: set[int] = set()
        for member_name in module.names:
            if member_name == module.base:
                continue
            link_idx: int | None = None
            for idx, (_, child_name, _, _, _) in enumerate(module.links):
                if idx not in used_links and child_name == member_name:
                    link_idx = idx
                    break
            if link_idx is not None:
                used_links.add(link_idx)
                lp_name, _, lp, lf, lh = module.links[link_idx]
                target.member(
                    member_name,
                    parent=lp_name,
                    pads=lp,
                    faces=lf,
                    hold=lh,
                    drive=member_name in module.drive,
                )
            else:
                target.member(
                    member_name,
                    parent=module.base,
                    drive=member_name in module.drive,
                )

        for idx, (lp_name, lc_name, lp, lf, lh) in enumerate(module.links):
            if idx not in used_links:
                target.link(lp_name, lc_name, pads=lp, faces=lf, hold=lh)

        for (member_name, mat_id, role_id), solids in module.parts.items():
            target.rigid = member_name
            target.role = role_id
            for solid_idx, solid in enumerate(solids):
                shifted_faces = [
                    [(x + ox, y + oy, z + oz) for x, y, z in face]
                    for face, _ in solid
                ]
                target.add(
                    mat_id,
                    shifted_faces,
                    f"{module.base}_{member_name}_{solid_idx}",
                )

        for slo, shi, axis in shifted_barrels:
            target.barrel(slo, shi, axis=axis)
    finally:
        target.rigid = saved_rigid
        target.role = saved_role

    return target
