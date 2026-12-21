"""Bit-exact reference for render::model::armor_ext::grain, in linear RGBA8."""
import numpy as np


def grain():
    y,x = np.indices((512,512),dtype=np.uint32)
    h = (x+y*512+617)*np.uint32(0x9E3779B9)
    h = (h ^ (h>>16))*np.uint32(0x7FEB352D)
    n = ((h ^ (h>>15))>>24).astype(np.int32)-128
    brush = sum(np.roll(n,i,axis=1) for i in range(-8,9))
    peel = sum(np.roll(n,(j,i),axis=(0,1)) for i in range(-1,2) for j in range(-1,2))
    field = 2*brush+3*peel+6*n
    dx = (np.roll(field,1,1)-np.roll(field,-1,1))//176
    dy = (np.roll(field,1,0)-np.roll(field,-1,0))//176
    return np.clip(128+np.stack((dx,dy,(brush+peel+5*n)//10,field//24),2),0,255).astype('u1')
