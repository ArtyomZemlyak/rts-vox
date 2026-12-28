"""VXM2 v2 offline codec. Opaque BC7 mode 6 and unsigned BC5, KTX2/Zstandard."""
import struct

import numpy as np
from PIL import Image
import zstandard as zstd

MAGIC = b"\xabKTX 20\xbb\r\n\x1a\n"
# Vulkan format, side. The emissive palette remains lossless QOI.
PROFILE = {"albedo": (146,4096), "normal": (141,4096),
           "orm": (145,4096), "burned_orm": (145,2048)}
WEIGHTS = np.array([0,4,9,13,17,21,26,30,34,38,43,47,51,55,60,64], np.int32)
_W_NORM = WEIGHTS.astype(np.float32) * (1.0 / 64.0)


def _pack_mode6(q_ends, idx):
    """Pack 7-bit endpoints (N,2,3) in [0..127] and 4-bit indices (N,16) into opaque mode-6 blocks."""
    q = q_ends.copy()
    ind = idx.astype(np.uint64).copy()
    reverse = ind[:, 0] >= 8
    q[reverse] = q[reverse, ::-1]
    ind[reverse] = 15 - ind[reverse]
    lo = np.full(len(q), 64 | (0x3fff << 49) | (1 << 63), "<u8")
    for ch in range(3):
        for i in range(2):
            lo |= q[:, i, ch].astype(np.uint64) << (7 + 14 * ch + 7 * i)
    hi = (ind << np.arange(0, 64, 4, dtype=np.uint64)).sum(1)
    hi += ind[:, 0] + 1  # bit 64 = P1, anchor index is only three bits
    return np.stack((lo, hi), 1).astype("<u8")


def _assign_indices_l2(p_int, ends):
    """Select exact 4-bit BC7 WEIGHTS index per texel minimizing integer L2 reconstruction error."""
    diff = (ends[:, 1] - ends[:, 0]).astype(np.float32)
    denom = np.maximum(1.0, (diff * diff).sum(1, keepdims=True))
    t = ((p_int.astype(np.float32) - ends[:, :1].astype(np.float32)) * diff[:, None]).sum(2) / denom
    est = np.clip(np.rint(t * 15.0).astype(np.int32), 0, 15)
    e0 = ends[:, 0:1, :]
    e1 = ends[:, 1:2, :]
    best_idx = est
    w0 = WEIGHTS[est][:, :, None]
    r0 = (e0 * (64 - w0) + e1 * w0 + 32) >> 6
    d0 = r0 - p_int
    best_err = (d0 * d0).sum(2)
    for delta in (-1, 1):
        cand = np.clip(est + delta, 0, 15)
        wc = WEIGHTS[cand][:, :, None]
        rc = (e0 * (64 - wc) + e1 * wc + 32) >> 6
        dc = rc - p_int
        err = (dc * dc).sum(2)
        take = err < best_err
        best_idx = np.where(take, cand, best_idx)
        best_err = np.where(take, err, best_err)
    return best_idx


def bc7(rgb):
    """Fit principal RGB axis with unbiased odd rounding, ALS least-squares, and per-channel 3x3 polish."""
    p_int = rgb.astype(np.int32)
    # Mode 6 with P0=P1=1 decodes odd endpoints in [1..255]; clamping L2 target at 1 avoids downward pull.
    p = np.maximum(1.0, rgb.astype(np.float32))
    center = p.mean(1, keepdims=True)
    d = p - center
    axis = d[np.arange(len(d)), np.argmax((d * d).sum(2), 1)].copy()
    flat_axis = (axis * axis).sum(1) < 1e-8
    axis[flat_axis] = (1.0, 0.0, 0.0)
    for _ in range(5):
        axis = (d * (d * axis[:, None]).sum(2, keepdims=True)).sum(1)
        norm = np.linalg.norm(axis, axis=1, keepdims=True)
        axis = np.where(norm > 1e-10, axis / np.maximum(1e-10, norm), (1.0, 0.0, 0.0))
    proj = (d * axis[:, None]).sum(2)
    span = np.stack((proj.min(1), proj.max(1)), 1)
    q_ends = np.clip(np.rint((center + span[:, :, None] * axis[:, None] - 1.0) * 0.5), 0, 127).astype(np.int32)

    for _ in range(3):
        ends = q_ends * 2 + 1
        idx = _assign_indices_l2(p_int, ends)
        w = _W_NORM[idx]
        u = 1.0 - w
        s00 = (u * u).sum(1)
        s01 = (u * w).sum(1)
        s11 = (w * w).sum(1)
        det = s00 * s11 - s01 * s01
        valid = det > 1e-4
        if not valid.any():
            break
        safe_det = np.where(valid, det, 1.0)[:, None]
        rhs0 = (u[:, :, None] * p).sum(1)
        rhs1 = (w[:, :, None] * p).sum(1)
        e0_f = (s11[:, None] * rhs0 - s01[:, None] * rhs1) / safe_det
        e1_f = (-s01[:, None] * rhs0 + s00[:, None] * rhs1) / safe_det
        lsq_q = np.clip(np.rint((np.stack((e0_f, e1_f), 1) - 1.0) * 0.5), 0, 127).astype(np.int32)
        q_ends[valid] = lsq_q[valid]

    idx = _assign_indices_l2(p_int, q_ends * 2 + 1)
    active = np.flatnonzero((p_int.max(1) - p_int.min(1)).max(1) > 2)
    if len(active):
        p_act = p_int[active]
        q_act = q_ends[active]
        w_int = WEIGHTS[idx[active]]
        u_int = 64 - w_int
        # With indices fixed, R, G, B decouple completely: exact 3x3 integer neighborhood polish per channel.
        for ch in range(3):
            pch = p_act[:, :, ch]
            q0_base = q_act[:, 0, ch]
            q1_base = q_act[:, 1, ch]
            best_q0 = q0_base
            best_q1 = q1_base
            best_err = np.full(len(p_act), 1 << 30, dtype=np.int32)
            for d0 in (-1, 0, 1):
                q0 = np.clip(q0_base + d0, 0, 127)
                a = q0[:, None] * 2 + 1
                for d1 in (-1, 0, 1):
                    q1 = np.clip(q1_base + d1, 0, 127)
                    b = q1[:, None] * 2 + 1
                    rec = (a * u_int + b * w_int + 32) >> 6
                    diff = rec - pch
                    err = (diff * diff).sum(1)
                    take = err < best_err
                    best_err = np.where(take, err, best_err)
                    best_q0 = np.where(take, q0, best_q0)
                    best_q1 = np.where(take, q1, best_q1)
            q_act[:, 0, ch] = best_q0
            q_act[:, 1, ch] = best_q1
        q_ends[active] = q_act
        idx[active] = _assign_indices_l2(p_act, q_act * 2 + 1)
    return _pack_mode6(q_ends, idx)


def refine_bc7_blocks(samples, blocks, threshold=54):
    """Chebyshev / Minimax + hybrid L2-Linf Mode-6 refiner for non-collinear multi-material blocks."""
    p_all = samples.astype(np.int32)
    dec0 = decode(blocks, False).astype(np.int32)
    diff0 = np.abs(p_all - dec0)
    cur_peak = diff0.max((1, 2))
    bad = np.flatnonzero(cur_peak > threshold)
    if not len(bad):
        return
    cur_energy = ((p_all[bad] - dec0[bad]) ** 2).sum((1, 2))
    best_peak = cur_peak[bad].copy()
    best_energy = cur_energy.copy()
    best_blocks = blocks[bad].copy()

    p = p_all[bad]
    pf = np.maximum(1.0, p.astype(np.float32))
    m = len(p)
    ar = np.arange(m)

    candidates = []
    # 1. 4 main space diagonals of the 3D RGB bounding box
    lo = pf.min(1)
    hi = pf.max(1)
    candidates.append((lo, hi))
    candidates.append((np.stack((lo[:, 0], lo[:, 1], hi[:, 2]), 1), np.stack((hi[:, 0], hi[:, 1], lo[:, 2]), 1)))
    candidates.append((np.stack((lo[:, 0], hi[:, 1], lo[:, 2]), 1), np.stack((hi[:, 0], lo[:, 1], hi[:, 2]), 1)))
    candidates.append((np.stack((lo[:, 0], hi[:, 1], hi[:, 2]), 1), np.stack((hi[:, 0], lo[:, 1], lo[:, 2]), 1)))

    # 2. Extreme triangle (p1, p2, p3) & exact 3D Chebyshev mid-altitude stabber lines!
    mean = pf.mean(1, keepdims=True)
    i1 = np.argmax(((pf - mean) ** 2).sum(2), 1)
    p1 = pf[ar, i1]
    i2 = np.argmax(((pf - p1[:, None]) ** 2).sum(2), 1)
    p2 = pf[ar, i2]
    ab = p2 - p1
    ab_len2 = np.maximum(1e-6, (ab * ab).sum(1, keepdims=True))
    t_all = ((pf - p1[:, None]) * ab[:, None]).sum(2) / ab_len2
    proj_all = p1[:, None] + np.clip(t_all, 0.0, 1.0)[:, :, None] * ab[:, None]
    i3 = np.argmax(((pf - proj_all) ** 2).sum(2), 1)
    p3 = pf[ar, i3]

    for pa, pb, pc in ((p1, p2, p3), (p1, p3, p2), (p2, p3, p1)):
        edge = pb - pa
        elen = np.maximum(1e-6, np.linalg.norm(edge, axis=1, keepdims=True))
        u_dir = edge / elen
        # Perpendicular altitude from opposite vertex pc onto line(pa, pb)
        alt = (pc - pa) - ((pc - pa) * u_dir).sum(1, keepdims=True) * u_dir
        for shift in (0.0, 0.35, 0.50, 0.65):
            origin = pa + shift * alt
            s = ((pf - origin[:, None]) * u_dir[:, None]).sum(2)
            candidates.append((
                origin + s.min(1, keepdims=True) * u_dir,
                origin + s.max(1, keepdims=True) * u_dir,
            ))

    # 3. IRLS L_p / minimax reweighted principal lines
    weights = np.ones((m, 16, 1), dtype=np.float32)
    cur_dec = dec0[bad].astype(np.float32)
    for _ in range(6):
        res = np.abs(pf - cur_dec).max(2, keepdims=True)
        weights = np.minimum(1e6, weights * (0.4 + (res / np.maximum(1.0, res.mean(1, keepdims=True))) ** 2))
        w_sum = weights.sum(1, keepdims=True)
        ctr = (pf * weights).sum(1, keepdims=True) / np.maximum(1e-6, w_sum)
        dc = pf - ctr
        cov = (dc * weights).transpose(0, 2, 1) @ dc
        ax = np.linalg.eigh(cov)[1][:, :, -1]
        pr = (dc * ax[:, None]).sum(2)
        line_pts = ctr + ax[:, None] * pr[:, :, None]
        rem = pf - line_pts
        mid_shift = 0.5 * (rem.max(1, keepdims=True) + rem.min(1, keepdims=True))
        c0 = ctr[:, 0] + mid_shift[:, 0] + pr.min(1, keepdims=True) * ax
        c1 = ctr[:, 0] + mid_shift[:, 0] + pr.max(1, keepdims=True) * ax
        candidates.append((c0, c1))
        # Quick preview decode to steer next IRLS step
        q_tmp = np.clip(np.rint((np.stack((c0, c1), 1) - 1.0) * 0.5), 0, 127).astype(np.int32)
        idx_tmp = _assign_indices_l2(p, q_tmp * 2 + 1)
        cur_dec = decode(_pack_mode6(q_tmp, idx_tmp), False).astype(np.float32)

    # Evaluate all candidates with minimax-aware index assignment + 5x5 decoupled channel endpoint polish
    w_lut = WEIGHTS[None, None, :, None]  # (1, 1, 16, 1)
    u_lut = 64 - w_lut
    for c0, c1 in candidates:
        q_ends = np.clip(np.rint((np.stack((c0, c1), 1) - 1.0) * 0.5), 0, 127).astype(np.int32)
        ends = q_ends * 2 + 1
        # Minimax-aware index assignment across all 16 weights
        rec_all = (ends[:, 0:1, None, :] * u_lut + ends[:, 1:2, None, :] * w_lut + 32) >> 6  # (M,1,16,3)
        adiff = np.abs(rec_all - p[:, :, None, :])  # (M, 16, 16, 3)
        pix_peak = adiff.max(3)
        pix_l2 = (adiff * adiff).sum(3)
        idx = np.argmin(pix_peak * pix_peak * 16 + pix_l2, axis=2)

        w_int = WEIGHTS[idx]
        u_int = 64 - w_int
        for ch in range(3):
            pch = p[:, :, ch]
            q0_b = q_ends[:, 0, ch]
            q1_b = q_ends[:, 1, ch]
            bq0 = q0_b
            bq1 = q1_b
            bcost = np.full(m, 1 << 60, dtype=np.int64)
            for d0 in (-2, -1, 0, 1, 2):
                q0 = np.clip(q0_b + d0, 0, 127)
                a = q0[:, None] * 2 + 1
                for d1 in (-2, -1, 0, 1, 2):
                    q1 = np.clip(q1_b + d1, 0, 127)
                    b = q1[:, None] * 2 + 1
                    rec = (a * u_int + b * w_int + 32) >> 6
                    df = np.abs(rec - pch).astype(np.int64)
                    pk = df.max(1)
                    l2 = (df * df).sum(1)
                    # Heavy penalty on >40 outliers + minimax peak + L2 fidelity
                    gt40 = np.maximum(0, df - 40)
                    cost = pk * pk * 20 + (gt40 * gt40).sum(1) * 16 + l2 * 2
                    take = cost < bcost
                    bcost = np.where(take, cost, bcost)
                    bq0 = np.where(take, q0, bq0)
                    bq1 = np.where(take, q1, bq1)
            q_ends[:, 0, ch] = bq0
            q_ends[:, 1, ch] = bq1

        # Re-assign optimal minimax indices for polished endpoints
        ends = q_ends * 2 + 1
        rec_all = (ends[:, 0:1, None, :] * u_lut + ends[:, 1:2, None, :] * w_lut + 32) >> 6
        adiff = np.abs(rec_all - p[:, :, None, :])
        pix_peak = adiff.max(3)
        pix_l2 = (adiff * adiff).sum(3)
        idx = np.argmin(pix_peak * pix_peak * 16 + pix_l2, axis=2)

        cand_blk = _pack_mode6(q_ends, idx)
        cand_dec = decode(cand_blk, False).astype(np.int32)
        cdiff = np.abs(p - cand_dec)
        c_peak = cdiff.max((1, 2))
        c_energy = (cdiff * cdiff).sum((1, 2))
        gain = best_peak.astype(np.int64) ** 2 - c_peak.astype(np.int64) ** 2
        better = ((c_peak < best_peak) & (c_energy <= best_energy + 7 * gain)) | (
            (c_peak == best_peak) & (c_energy < best_energy)
        )
        best_blocks[better] = cand_blk[better]
        best_peak[better] = c_peak[better]
        best_energy[better] = c_energy[better]

    blocks[bad] = best_blocks


def bc4(p):
    p = p.astype(np.int32)
    a,b = p.max(1),p.min(1)
    q = np.rint((a[:,None]-p)*7/np.maximum(1,a-b)[:,None]).astype(np.int32)
    idx = np.where(q==0,0,np.where(q==7,1,q+1)).astype(np.uint64)
    return (a+256*b).astype(np.uint64) | (idx << np.arange(16,64,3,dtype=np.uint64)).sum(1)


def decode(blocks, normal):
    """Independent bit unpack for quality checks and package readback."""
    lo,hi = blocks.T
    if normal:
        channels = []
        for word in (lo,hi):
            a,b = [(word[:,None]>>i & 255).astype(np.int32) for i in (0,8)]
            i = (word[:,None]>>np.arange(16,64,3,dtype=np.uint64)&7).astype(np.int32)
            if np.any(a<b):
                raise ValueError("Unexpected BC4 endpoint order")
            channels.append(np.where(i==0,a,np.where(i==1,b,((8-i)*a+(i-1)*b+3)//7)))
        x,y = channels
        zz = 127.5**2-(x-127.5)**2-(y-127.5)**2
        return np.stack((x,y,np.rint(127.5+np.sqrt(np.maximum(0,zz)))),2).astype('u1')
    if np.any(lo&127 != 64) or np.any(lo>>49 != 32767) or np.any(hi&1 != 1):
        raise ValueError("Expected opaque BC7 mode 6")
    w = WEIGHTS[hi[:,None]>>np.arange(0,64,4,dtype=np.uint64)&15]
    w[:,0] = WEIGHTS[hi>>1&7]
    pairs = ((lo[:,None]>>np.arange(7,49,7,dtype=np.uint64)&127)*2+1).astype(np.int32)
    return ((pairs[:,None,::2]*(64-w[:,:,None])+pairs[:,None,1::2]*w[:,:,None]+32)>>6).astype('u1')


def outside_disc(blocks):
    """Rust normal_block tests the entire Cartesian product of BC4 endpoints."""
    a = (blocks & 255).astype(np.int32)
    b = ((blocks >> 8) & 255).astype(np.int32)
    mx, my = np.maximum(abs(2*a-255), abs(2*b-255)).T
    return mx*mx + my*my > 255**2


def compress(image, normal):
    n = len(image)
    if n < 4:
        image = np.pad(image, ((0,4-n),(0,4-n),(0,0)),mode='edge')
    pixels = image.reshape(-1,4,max(1,n//4),4,3).transpose(0,2,1,3,4).reshape(-1,16,3)
    out = bytearray()
    for start in range(0,len(pixels),32768):
        p = pixels[start:start+32768]
        if normal:
            blocks = np.stack([bc4(p[:,:,i]) for i in range(2)],1).astype('<u8')
            # Independent XY quantization and 4x4 endpoint bounding boxes can overshoot
            # the unit disc checked by crates/render/src/model/bc.rs::normal_block.
            for _ in range(12):
                xy = decode(blocks,True)[:,:,:2].astype('f')-127.5
                bad = (((xy*xy).sum(2) > 126.5**2).any(1)) | outside_disc(blocks)
                if not bad.any():
                    break
                safe = np.rint(xy[bad]*.90+127.5)
                blocks[bad] = np.stack([bc4(safe[:,:,i]) for i in range(2)],1)
            else:
                raise ValueError("Unsafe BC5 normals")
        else:
            blocks = bc7(p)
            refine_bc7_blocks(p, blocks)
        out.extend(blocks.tobytes())
    return bytes(out)


def _expected_dfd(fmt, normal):
    samples = b"".join(struct.pack("<HBB4xII",i*64,63 if normal else 127,i,0,0xffffffff)
                       for i in range(2 if normal else 1))
    return struct.pack("<IIHH4B4B8B",28+len(samples),0,2,24+len(samples),
                       132 if normal else 134,1,2 if fmt==146 else 1,0,
                       3,3,0,0,16,0,0,0,0,0,0,0)+samples


def profile(side):
    if side == PROFILE["albedo"][1]:
        return PROFILE
    if side != 2048:
        raise ValueError("Expected a 2048 or 4096 BC profile")
    return {name: (fmt, side//2 if name == "burned_orm" else side)
            for name, (fmt, _) in PROFILE.items()}


def texture_profile(albedo):
    if len(albedo) < 28 or not albedo.startswith(MAGIC):
        raise ValueError("Invalid KTX2 header")
    return profile(struct.unpack_from("<I", albedo, 20)[0])


def ktx(name, levels, *, side=None):
    fmt, default = PROFILE[name]
    side = default if side is None else side
    normal = name == "normal"
    if len(levels) != side.bit_length():
        raise ValueError("Incomplete mip chain")
    # Khronos basic DFD, 4x4 blocks, non-premultiplied, BT.709.
    dfd = _expected_dfd(fmt, normal)
    off = 80+24*len(levels)
    header = MAGIC+struct.pack("<13I2Q",fmt,1,side,side,0,0,1,len(levels),2,off,len(dfd),0,0,0,0)
    index, data = [], bytearray(dfd)
    for raw in reversed(levels):
        frame = zstd.ZstdCompressor(level=12,write_checksum=True).compress(raw)
        index.append(struct.pack("<QQQ",off+len(data),len(frame),len(raw)))
        data.extend(frame)
    return header+b"".join(reversed(index))+data


def read_ktx(name, blob, *, side=None):
    fmt, default_side = PROFILE[name]
    if side is None:
        if len(blob)<28:
            raise ValueError("Truncated KTX2 header")
        side, = struct.unpack_from("<I",blob,20)
        if side not in (default_side,profile(2048)[name][1]):
            raise ValueError("Unsupported KTX2 side")
    normal = name == "normal"
    count = side.bit_length()
    dfd = _expected_dfd(fmt, normal)
    dfd_off = 80 + 24 * count
    expected_hdr = (fmt,1,side,side,0,0,1,count,2,dfd_off,len(dfd),0,0,0,0)
    if (len(blob) < dfd_off + len(dfd) or blob[:12] != MAGIC
            or struct.unpack_from("<13I2Q", blob, 12) != expected_hdr
            or blob[dfd_off:dfd_off + len(dfd)] != dfd):
        raise ValueError("Invalid v2 texture or Khronos DFD")
    at = dfd_off + len(dfd)
    base = None
    for level in reversed(range(count)):
        offset,frame_len,size = struct.unpack_from("<QQQ",blob,80+level*24)
        n = side>>level
        if offset != at or size != max(n,4)**2 or offset+frame_len > len(blob):
            raise ValueError("Invalid mip extent")
        at += frame_len
        raw = zstd.ZstdDecompressor().decompress(blob[offset:offset+frame_len],max_output_size=size,
                                                 allow_extra_data=False)
        if len(raw)!=size:
            raise ValueError("Invalid mip payload")
        blocks = np.frombuffer(raw,'<u8').reshape(-1,2)
        if normal:
            if outside_disc(blocks).any():
                raise ValueError("BC5 block exceeds engine normal_block disc")
            # Six-value BC4 blocks reserve selectors 6 and 7 for 0 and 255.
            words = blocks[(blocks & 255) <= ((blocks >> 8) & 255)]
            if any(np.any(((words >> shift) & 7) >= 6) for shift in range(16, 64, 3)):
                raise ValueError("BC5 block uses an extreme six-value selector")
        pixels = np.concatenate([decode(blocks[i:i+32768],normal)
                                 for i in range(0,len(blocks),32768)])
        if normal and np.any(((pixels[:,:,:2].astype('f')-127.5)**2).sum(2)>127.5**2):
            raise ValueError("Invalid normal")
        if not level:
            base = pixels.reshape(side//4,side//4,4,4,3).transpose(0,2,1,3,4).reshape(side,side,3)
    if at != len(blob):
        raise ValueError("Trailing KTX2 bytes")
    return base


def mip_bytes(side):
    return sum(max(side>>i,4)**2 for i in range(side.bit_length()))


def reduce(a):
    n = len(a)//2
    return a.reshape(n,2,n,2,-1).mean((1,3),dtype='f')


def encode(maps, *, side=None):
    if side is None:
        if isinstance(maps["albedo"], np.ndarray):
            side = len(maps["albedo"])
        else:
            with Image.open(maps["albedo"]) as im:
                side = im.width
    return _encode_pbr(maps, side, profile(side))


def encode_surface(maps, *, side):
    """Static scenery shares the material codec but has no burned variant."""
    if type(side) is not int or not 4 <= side <= 4096 or side & (side - 1):
        raise ValueError("A surface map must be a power of two from 4 to 4096")
    spec = {name: (PROFILE[name][0], side) for name in ("albedo", "normal", "orm")}
    return _encode_pbr(maps, side, spec)


def _encode_pbr(maps, side, spec):
    def load(key):
        if isinstance(maps[key], np.ndarray):
            image = maps[key]
            if image.shape != (side,side,3) or image.dtype != np.uint8:
                raise ValueError(f"V2 requires opaque {side}-square RGB8 inputs")
            return image
        with Image.open(maps[key]) as im:
            if im.size!=(side,side) or ("A" in im.getbands() and im.getchannel("A").getextrema()!=(255,255)):
                raise ValueError(f"V2 requires opaque {side}-square inputs")
            return np.array(im.convert("RGB"))
    def quant(a):
        return np.clip(a*255+.5,0,255).astype('u1')
    albedo,norm,orm = map(load,("albedo","normal","orm"))
    levels = {k:[] for k in spec}
    while True:
        for name,base in (("albedo",albedo),("normal",norm),("orm",orm)):
            levels[name].append(compress(base,name=="normal"))
        if "burned_orm" in spec and len(orm)<=spec["burned_orm"][1]:
            cold = orm.copy()
            cold[:,:,1] = np.maximum(200,cold[:,:,1])
            cold[:,:,2] //= 2
            levels["burned_orm"].append(compress(cold,False))
        if len(norm)==1:
            break
        c = albedo.astype('f')/255
        c = reduce(np.where(c<=.04045,c/12.92,((c+.055)/1.055)**2.4))
        albedo = quant(np.where(c<=.0031308,12.92*c,1.055*c**(1/2.4)-.055))
        # Toksvig variance from the uncompressed normals, in GGX alpha squared.
        n = reduce(norm.astype('f')/127.5-1)
        length = np.maximum(1e-6,np.linalg.norm(n,axis=2))
        norm = quant(.5+.5*n/length[:,:,None])
        o = orm.astype('f')/255
        o[:,:,1] **= 4
        o = reduce(o)
        o[:,:,1] = (o[:,:,1]+.35*np.maximum(0,1-length))**.25
        orm = quant(o)
    return {name:ktx(name,data,side=spec[name][1]) for name,data in levels.items()}
