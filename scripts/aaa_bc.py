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


def bc7(rgb):
    """Fit the principal RGB axis, then project samples onto quantized endpoints."""
    p = rgb.astype('f')
    center = p.mean(1,keepdims=True)
    d = p-center
    axis = d[np.arange(len(d)), np.argmax((d*d).sum(2),1)]
    for _ in range(3):
        axis = (d*(d*axis[:,None]).sum(2,keepdims=True)).sum(1)
        axis /= np.maximum(1e-10,np.linalg.norm(axis,axis=1,keepdims=True))
    proj = (d*axis[:,None]).sum(2)
    span = np.stack((proj.min(1),proj.max(1)),1)
    # P bits set for both endpoints keep alpha exactly 255.
    ends = np.clip(center+span[:,:,None]*axis[:,None],0,255).astype(np.int32) | 1
    diff = ends[:,1]-ends[:,0]
    q = ((p-ends[:,:1])*diff[:,None]).sum(2)/np.maximum(1,(diff*diff).sum(1))[:,None]
    idx = np.clip(np.rint(q*15),0,15).astype(np.uint64)
    reverse = idx[:,0] >= 8
    ends[reverse] = ends[reverse,::-1]
    idx[reverse] = 15-idx[reverse]
    lo = np.full(len(p), 64 | (0x3fff << 49) | (1 << 63), '<u8')
    for ch in range(3):
        for i in range(2):
            lo |= (ends[:,i,ch].astype(np.uint64)>>1) << (7+14*ch+7*i)
    hi = (idx << np.arange(0,64,4,dtype=np.uint64)).sum(1)
    hi += idx[:,0]+1  # bit 64 = P1, anchor index is only three bits
    return np.stack((lo,hi),1).astype('<u8')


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
            # Independent XY quantization can overshoot near the horizon.
            for _ in range(4):
                xy = decode(blocks,True)[:,:,:2].astype('f')-127.5
                bad = ((xy*xy).sum(2) > 126.5**2).any(1)
                if not bad.any():
                    break
                safe = np.rint(xy[bad]*.96+127.5)
                blocks[bad] = np.stack([bc4(safe[:,:,i]) for i in range(2)],1)
            else:
                raise ValueError("Unsafe BC5 normals")
        else:
            blocks = bc7(p)
        out.extend(blocks.tobytes())
    return bytes(out)


def ktx(name, levels):
    fmt, side = PROFILE[name]
    normal = name == "normal"
    if len(levels) != side.bit_length():
        raise ValueError("Incomplete mip chain")
    # Khronos basic DFD, 4x4 blocks, non-premultiplied, BT.709.
    samples = b"".join(struct.pack("<HBB4xII",i*64,63 if normal else 127,i,0,0xffffffff)
                       for i in range(2 if normal else 1))
    dfd = struct.pack("<IIHH4B4B8B",28+len(samples),0,2,24+len(samples),
                      132 if normal else 134,1,2 if fmt==146 else 1,0,
                      3,3,0,0,16,0,0,0,0,0,0,0)+samples
    off = 80+24*len(levels)
    header = MAGIC+struct.pack("<13I2Q",fmt,1,side,side,0,0,1,len(levels),2,off,len(dfd),0,0,0,0)
    index, data = [], bytearray(dfd)
    for raw in reversed(levels):
        frame = zstd.ZstdCompressor(level=12,write_checksum=True).compress(raw)
        index.append(struct.pack("<QQQ",off+len(data),len(frame),len(raw)))
        data.extend(frame)
    return header+b"".join(reversed(index))+data


def read_ktx(name, blob):
    fmt,side = PROFILE[name]
    if blob[:12]!=MAGIC or struct.unpack_from("<9I",blob,12)!=(fmt,1,side,side,0,0,1,side.bit_length(),2):
        raise ValueError("Invalid v2 texture")
    for level in range(side.bit_length()):
        offset,count,size = struct.unpack_from("<QQQ",blob,80+level*24)
        n = side>>level
        if size!=max(n,4)**2 or offset+count>len(blob):
            raise ValueError("Invalid mip extent")
        raw = zstd.ZstdDecompressor().decompress(blob[offset:offset+count],max_output_size=size)
        if len(raw)!=size:
            raise ValueError("Invalid mip payload")
        blocks = np.frombuffer(raw,'<u8').reshape(-1,2)
        pixels = np.concatenate([decode(blocks[i:i+32768],name=="normal")
                                 for i in range(0,len(blocks),32768)])
        if name=="normal" and np.any(((pixels[:,:,:2].astype('f')-127.5)**2).sum(2)>127.5**2):
            raise ValueError("Invalid normal")
        if not level:
            base = pixels.reshape(side//4,side//4,4,4,3).transpose(0,2,1,3,4).reshape(side,side,3)
    return base


def mip_bytes(side):
    return sum(max(side>>i,4)**2 for i in range(side.bit_length()))


def reduce(a):
    n = len(a)//2
    return a.reshape(n,2,n,2,-1).mean((1,3),dtype='f')


def encode(maps):
    def load(key):
        with Image.open(maps[key]) as im:
            if im.size!=(4096,4096) or ("A" in im.getbands() and im.getextrema()[3]!=(255,255)):
                raise ValueError("V2 requires opaque 4096-square inputs")
            return np.array(im.convert("RGB"))
    def quant(a):
        return np.clip(a*255+.5,0,255).astype('u1')
    albedo,norm,orm = map(load,("albedo","normal","orm"))
    levels = {k:[] for k in PROFILE}
    while True:
        for name,base in (("albedo",albedo),("normal",norm),("orm",orm)):
            levels[name].append(compress(base,name=="normal"))
        if len(orm)<=2048:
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
    return {name:ktx(name,data) for name,data in levels.items()}
