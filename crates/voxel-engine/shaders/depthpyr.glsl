// Min-depth pyramid over the previous frame's depth: levels 1..8 (2 px to
// 256 px blocks), each stored raw and dilated (min over the 3x3 block
// neighbourhood). Level sizes round up; out-of-screen blocks are ignored.
// Requires frame.glsl.

const int PYR_LEVELS = 8;

ivec2 pyrSize(int level) {
    ivec2 res = ivec2(pc.params.zw);
    return (res + ivec2((1 << level) - 1)) >> level;
}

// Offset of a level in the buffer; dilated levels follow all raw ones.
int pyrOffset(int level, bool dilated) {
    int off = 0;
    int total = 0;
    for (int l = 1; l <= PYR_LEVELS; l++) {
        ivec2 s = pyrSize(l);
        if (l < level) off += s.x * s.y;
        total += s.x * s.y;
    }
    return dilated ? off + total : off;
}
