"""Modules fill surviving rectangular owners. Trim never spans an air cut."""
from .geometry import box


def module(kind):
    out = []
    color = dict(wall=0xceb79a, hangar=0x899899, masonry=0xa3937c, roof=0x974935,
                 zinc=0x556672, deck=0x646568, pier=0x9c9788, rail=0x777d7c, frame=0x444c4c)[kind]
    box(out, (0, 0, 0), (1, 1, 1), color)
    if kind in ('roof', 'zinc', 'deck'):
        for i in range(2 if kind == "deck" else 6):
            x = i/2 if kind == "deck" else i/6
            box(out, (x, 1, 0), (x+.014, 1.029, 1), 0x42494b if kind != 'roof' else 0x683629)
        box(out, (0, 1, 0), (1, 1.017, .015), 0x353942)
        if kind == 'deck':
            # Longitudinal expansion joints and cast steel fascia.
            box(out, (.49, 1.002, .18), (.506, 1.022, .76), 0xdab264)
            for x in (-.003, .997):
                box(out, (x, .06, 0), (x+.006, .24, 1), 0x383d43)
                box(out, (x, .76, 0), (x+.006, .9, 1), 0xaba493)
                for z in (.08, .55):
                    box(out, (x-.001, .24, z), (x+.007, .76, z+.04), 0x464e53)
        else:
            for z in (-.002, 1.):
                box(out, (0, .04, z), (1, .32, z+.002), 0x4c3b35)
                for x in (.08, .52, .94):
                    box(out, (x, .34, z), (x+.02, .87, z+.002), 0x5c5145)
        return out
    if kind == 'frame':
        return out
    # End faces stay visible on solid city blocks and bridge piers.
    if kind in ('masonry', 'pier', 'hangar'):
        for end in (0, 1):
            def face(z, y, width, height, d, tint):
                x = 1 if end else -d
                box(out, (x, y, z), (x+d, y+height, z+width), tint)
            face(0, 0, 1, .15, .005, 0x625e55)
            face(0, .9, 1, .10, .006, 0x565654)
            for z in (.035, .87):
                face(z, .15, .095, .75, .007, 0x766c62)
            if kind == 'pier':
                face(0, .75, 1, .065, .008, 0xbe873a)
            else:
                for z in (.19, .56):
                    face(z, .34, .25, .46, .004, 0x4e4b46)
                    face(z+.015, .37, .22, .39, .006, 0x304450)
                    face(z+.112, .37, .019, .39, .008, 0xcbbfa6)
                    face(z-.02, .32, .29, .041, .009, 0xe1cfad)
    # Long faces run along local X. The runtime rotates side walls.
    for side in (0, 1):
        def trim(x, y, w, h, depth, tint):
            z = 1 if side else -depth
            box(out, (x, y, z), (x+w, y+h, z+depth), tint)
        trim(0, 0, 1, .128, .008, 0x585852)
        trim(0, .91, 1, .09, .011, 0x464c50)
        if kind in ('pier', 'rail'):
            for x in (.025, .86):
                trim(x, .128, .115, .782, .009, 0x686966)
            trim(0, .75, 1, .072, .011, 0xbe873a)
        else:
            for i in range(3):
                x = i/3
                trim(x, .13, .036, .78, .016, 0x736757)
                trim(x+.075, .38, .216, .39, .009, 0x434443)
                trim(x+.088, .405, .19, .338, .015, 0x29414a)
                trim(x+.17, .405, .016, .34, .019, 0xada692)
                trim(x+.064, .348, .24, .034, .024, 0xd3c6aa)
    return out
