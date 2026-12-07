"""Minimal PNG (rgba8, non-interlaced) reader + iteration-heatmap stats."""
import sys, zlib, struct

def read_png(path):
    data = open(path, 'rb').read()
    pos, idat, w, h = 8, b'', 0, 0
    while pos < len(data):
        ln, typ = struct.unpack('>I4s', data[pos:pos + 8])
        body = data[pos + 8:pos + 8 + ln]
        if typ == b'IHDR':
            w, h, depth, ctype = struct.unpack('>IIBB', body[:10])
            assert depth == 8 and ctype == 6
        elif typ == b'IDAT':
            idat += body
        pos += 12 + ln
    raw = zlib.decompress(idat)
    stride = w * 4
    out = bytearray(h * stride)
    prev = bytearray(stride)
    p = 0
    for y in range(h):
        f = raw[p]; p += 1
        line = bytearray(raw[p:p + stride]); p += stride
        if f == 1:
            for i in range(4, stride): line[i] = (line[i] + line[i - 4]) & 255
        elif f == 2:
            for i in range(stride): line[i] = (line[i] + prev[i]) & 255
        elif f == 3:
            for i in range(stride):
                a = line[i - 4] if i >= 4 else 0
                line[i] = (line[i] + ((a + prev[i]) >> 1)) & 255
        elif f == 4:
            for i in range(stride):
                a = line[i - 4] if i >= 4 else 0
                b = prev[i]
                c = prev[i - 4] if i >= 4 else 0
                pa, pb, pc = abs(b - c), abs(a - c), abs(a + b - 2 * c)
                pr = a if pa <= pb and pa <= pc else (b if pb <= pc else c)
                line[i] = (line[i] + pr) & 255
        out[y * stride:(y + 1) * stride] = line
        prev = line
    return w, h, out

if __name__ == '__main__':
    w, h, px = read_png(sys.argv[1])
    # heat: red channel = (iters/384) display-encoded with gamma 2.2
    lut = [384.0 * (i / 255.0) ** 2.2 for i in range(256)]
    hist = [0] * 256
    for i in range(0, len(px), 4):
        hist[px[i]] += 1
    n = w * h
    mean = sum(lut[i] * c for i, c in enumerate(hist)) / n
    acc, med, p90 = 0, None, None
    for i, c in enumerate(hist):
        acc += c
        if med is None and acc >= n * 0.5: med = lut[i]
        if p90 is None and acc >= n * 0.9: p90 = lut[i]
    print(f"{sys.argv[1].split('/')[-1]}: mean {mean:.1f} iterations/ray, median {med:.1f}, p90 {p90:.1f}")
