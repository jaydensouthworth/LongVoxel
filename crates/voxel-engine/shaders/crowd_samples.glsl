// How many of a pixel's four samples the mesh of a figure draws when
// the mesh has `share` sixteenths of it and its distant view the rest.
// Nothing given means the whole of it.
int tierSamples(int share) {
    if (share==0) return 4;
    ivec2 at = ivec2(gl_FragCoord.xy) & 1;
    return clamp((share + ((at.x*2 + at.y*3) & 3)) >> 2,0,4);
}


int coveredSamples(int both){
    int level = both & 7;
    // Changing over to its distant view, a mesh is drawn on its share
    // of the samples and the view on the rest (crowd_far.frag, by the
    // same count). Sixteenths: quarters of a pixel's four samples, and
    // quarters again over each two by two pixels.
    int share = (both >> 3) & 15;
    int first = (0xfb910 >> (tierSamples(share)*4)) & 15;
    int sight = (0xfb910 >> (level*4)) & 15;
    // Test the actual fragment, not the pivot of a long object. Key
    // generation and colour must keep precisely the same MSAA samples.
    int lens = both >> 8;
    if (lens > 0) {
        float t = (32./float(lens))/gl_FragCoord.w;
        int q = int(16.*smoothstep(0.40,1.,t)+.5);
        if (q==0) return 0;
        sight &= (0xfb910 >> (tierSamples(q)*4)) & 15;
    }
    return sight & ((both & 128) != 0 ? ~first : first);
}
