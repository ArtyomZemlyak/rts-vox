"""Silhouette-preserving depth pass for registered image-unit sheets."""

KEY = (255, 0, 255)
VIEWS = ("front", "side", "top")


def relief(size, hull, masks, depth_masks, colors, *, coherent=False):
    """Treat generated grey levels as relative relief. Never erase a projected ray.

    A voxel can retreat one step if it has backing and all its side neighbours
    can still reach one another via the same backing plane. This local test
    preserves 6-connectivity, including one-cell bridges.
    """
    nx, ny, nz = size
    body = bytearray(hull)
    iou, offsets = {}, {}
    for key in VIEWS:
        a, b = masks[key], depth_masks[key]
        common = sum(x & y for x,y in zip(a,b))
        iou[key] = common / (sum(a)+sum(b)-common)
        if iou[key] < 0.94:
            raise ValueError(f"{key} depth silhouette mismatch ({iou[key]:.2%})")
        raw = colors[key]
        gray = [sum(c)//3 if c != KEY else None for c in zip(raw[::3],raw[1::3],raw[2::3])]
        valid = [i for i,y in enumerate(gray) if y is not None]
        if sum(max(raw[i*3:i*3+3])-min(raw[i*3:i*3+3]) > 25 for i in valid) > len(valid)*0.08:
            raise ValueError(f"{key} needs a grayscale depth pass")
        levels = sorted(gray[i] for i in valid)
        if not levels or levels[-1] - levels[0] < 70:
            raise ValueError(f"{key} depth has no usable contrast")
        if coherent:
            # Remap compressed depth ranges, ignoring sparse extreme outliers.
            trim = len(levels)//50
            lo, hi = levels[trim], levels[-1-trim]
            if hi-lo < 70:
                lo, hi = levels[0], levels[-1]
            for i in valid:
                gray[i] = max(0, min(255, (gray[i]-lo)*255//(hi-lo)))
        w = nz if key == "front" else nx
        offsets[key] = []
        for i in range(len(a)):
            start = (i//w)*4*w + 2*(i%w)
            values = [gray[k] for k in (start, start+1, start+2*w, start+2*w+1) if gray[k] is not None]
            offsets[key].append((255-sum(values)//len(values)+31)//64 if a[i] and b[i] and values else 0)

        # Suppress single-pixel texture in synthetic depth. Retain the authoring
        # grid. Hybrid cuts one step, classic permits two per visible side.
        source = offsets[key].copy()
        for i in range(len(source)):
            if not (a[i] and b[i]):
                continue
            votes = sorted(source[j] for j in (i-w,i-1,i,i+1,i+w)
                           if 0 <= j < len(a) and abs(j%w-i%w) <= 1 and a[j] and b[j])
            if coherent:
                # The centre and its full cross must support a recessed patch.
                # Single pixels and silhouette edges keep their colour detail.
                offsets[key][i] = int(len(votes) == 5 and source[i] >= 2 and sum(votes) >= 10)
            else:
                offsets[key][i] = (votes[len(votes)//2]+1)//2

    counts = [[0]*(ny*nz), [0]*(nx*nz), [0]*(nx*ny)]
    def rays(x,y,z):
        return y+ny*z, x+nx*z, x+nx*y

    for p, solid in enumerate(hull):
        if solid:
            for column, r in zip(counts, rays(p%nx, p//nx%ny, p//(nx*ny))):
                column[r] += 1
    steps = (1, nx, nx*ny)
    def candidate(axis, sign, u, v):
        pos = [[nx-1, ny-1-v, u], [u, ny-1, v], [u, ny-1-v, nz-1 if sign < 0 else 0]][axis]
        p = sum(a*b for a,b in zip(pos,steps))
        step = sign*steps[axis]
        while 0 <= pos[axis] < size[axis] and not body[p]:
            p += step
            pos[axis] += sign
        if not 0 <= pos[axis]+sign < size[axis] or not body[p+step]:
            return None
        rr = rays(*pos)
        if any(c[r] < 2 for c,r in zip(counts,rr)):
            return None
        if any(body[p+j*d] and not body[p+j*d+step]
               for k,d in enumerate(steps) if k != axis for j in (-1,1)
               if 0 <= pos[k]+j < size[k]):
            return None
        return p, rr

    removed = {}
    for key, axis, sign in (("top",1,-1), ("side",2,-1), ("side",2,1), ("front",0,-1)):
        paired = coherent and axis == 2
        if paired and sign == 1:
            continue
        w = nz if axis == 0 else nx
        cut = 0
        for i, amount in enumerate(offsets[key]):
            u, v = i%w, i//w
            for _ in range(amount):
                first = candidate(axis, sign, u, v)
                if first is None:
                    break
                pending = [first]
                if paired:
                    # Both sides use one image. Check both endpoints before
                    # mutation, leaving at least one witness on their common ray.
                    if counts[2][first[1][2]] < 3:
                        break
                    opposite = candidate(axis, -sign, u, v)
                    if opposite is None:
                        break
                    pending.append(opposite)
                for p, rr in pending:
                    for c,r in zip(counts,rr):
                        c[r] -= 1
                    body[p] = 0
                    cut += 1
        removed[key] = removed.get(key, 0) + cut
    return bytes(body), dict(iou=iou, removed=removed)
