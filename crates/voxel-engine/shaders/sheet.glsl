// Liquid lying on the ground in sheets (voxel-sim's sheet.rs simulates it,
// sheet.rs here keeps what is drawn of it): where it is, for whoever asks.
// After frame.glsl.
//
// What is drawn of a sheet is voxels of it. Over each voxel's column of
// ground its surface stands where the cells about it say - taken smoothly
// from one cell's middle to the next, at the column's own middle, and to
// the nearest voxel: flat on top, with sides where the next column stands
// lower, as the ground it lies on is. (A cell drawn as one block made
// terraces of a stream on a slope: a paddy field.) Far off, where a voxel
// is under a pixel, a cell is one level.

// (of each cell of each tile shown, sixteen bits each: r = its surface, in
// SHEET_UNITs over what the tile's heights are counted from, or 65535 -
// it has none; g = the highest surface among it and the cells about it,
// likewise; b = how deep the liquid is under it, in SHEET_UNITs - over a
// bank, as deep as the deepest beside it; a = its bits)
layout(binding = 37, rgba16ui) uniform readonly uimage2D sheetTop;
// (of each tile of the ground about the eye: r = its place in that image,
// one more - 0: no sheet there; g = what its heights are counted from, a
// whole number of SHEET_UNITs at or under its lowest surface, metres up -
// of a tile that is one level all over, that level; b = its highest
// surface; a = its bits: 1 - one level all over, with no film in it: a
// plane; 2 - its liquid changed within the last quarter second)
layout(binding = 38, rgba32f) uniform readonly image2D sheetMap;

const int SHEET_TILE = 64;
const int SHEET_ACROSS = 32;
const float SHEET_UNIT = 1.0 / 256.0;
// A cell's bits: the liquid over it is the world's own, in the tree; it is
// a film, too thin to draw as a surface - whoever simulates the sheet says
// which (of a bank: all the liquid beside it is); it is a bank - no
// liquid, the level of what lies beside it; neither in it nor beside it
// has liquid a side that would show - an end to liquid three quarters of
// a voxel deep and more, or a fall of more than a step; nor within
// SHEET_QUIET_REACH cells of it (said of cells with no surface too); and
// (from its tile) its liquid is changing.
const uint SHEET_HELD = 1u;
const uint SHEET_FILM = 2u;
const uint SHEET_BANK = 4u;
const uint SHEET_FILMS = 8u;
const uint SHEET_QUIET = 16u;
const uint SHEET_RUNS = 32u;
const int SHEET_QUIET_REACH = 4;
// Between a cell that is a film and one that is not, the surface is drawn
// from where the liquid is this deep (see `sheetAt`).
const float SHEET_THIN = 1.25 * VOXEL_M;

struct SheetCell {
    float top;  // its surface, metres up; under -1e29: it has none
    float most; // no voxel of it stands higher
    float deep; // how deep the liquid is under it (a bank: as beside it)
    uint bits;
};

// (the last tile asked about: a ray's questions are mostly of one tile)
ivec2 sheetTileAt = ivec2(-1048576);
vec4 sheetTileWord = vec4(0.0);

// What the map says of the tile `tile` (tiles from the map's corner): one
// read, or none if it was the last one asked about.
vec4 sheetTile(ivec2 tile) {
    if (tile != sheetTileAt) {
        sheetTileAt = tile;
        int size = int(pc.sheetMap.w);
        sheetTileWord = any(lessThan(tile, ivec2(0))) || any(greaterThanEqual(tile, ivec2(size)))
            ? vec4(0.0) : imageLoad(sheetMap, tile);
    }
    return sheetTileWord;
}

// The cell `c` (cells from the map's corner).
SheetCell sheetCell(ivec2 c) {
    SheetCell s = SheetCell(-1e30, -1e30, 0.0, 0u);
    vec4 word = sheetTile(c >> 6);
    int slot = int(word.r) - 1;
    if (slot < 0) return s;
    uvec4 q = imageLoad(sheetTop, ivec2(slot % SHEET_ACROSS, slot / SHEET_ACROSS) * SHEET_TILE + (c & 63));
    s.bits = q.a;
    if (q.r == 65535u) return s;
    uint said = uint(word.a);
    // (A tile that is one level all over is that level exactly. Its cells'
    // own heights are within a voxel of it, and four millimetres' rounding
    // of one that stands at the middle between two voxels would put a
    // step in a lake at rest.)
    s.top = (said & 1u) != 0u ? word.g : word.g + float(q.r) * SHEET_UNIT;
    s.most = word.g + float(q.g) * SHEET_UNIT;
    s.deep = float(q.b) * SHEET_UNIT;
    s.bits = q.a | ((said & 2u) << 4);
    return s;
}

// Is there no side of liquid within SHEET_QUIET_REACH cells of the cell
// `c`? (A tile with no sheet has none; but the tile beside it may, and
// what lies in that is not this tile's to say.)
bool sheetQuiet(ivec2 c) {
    SheetCell s = sheetCell(c);
    if (sheetTileWord.r > 0.5) return (s.bits & SHEET_QUIET) != 0u;
    ivec2 in_ = c & 63;
    return all(greaterThanEqual(in_, ivec2(SHEET_QUIET_REACH))) && all(lessThan(in_, ivec2(SHEET_TILE - SHEET_QUIET_REACH)));
}

// The sheet over a point.
struct Wet {
    float top;   // its surface there as it is drawn - to the voxel - metres up; under -1e29: none
    float deep;  // how deep the liquid is thereabouts, the cells about weighed - a bank as deep as what lies beside it
    float lies;  // ... how deep it lies there: a bank has none
    float own;   // ... and of the sheet's own liquid alone: none over a bank, nor where the tree holds it
    float slope; // how far apart the surfaces of the cells about stand (metres): it lies level, or runs
    float film;  // how much of what lies about is a film, too thin to draw: 0 - none of it, 1 - all
    bool drawn;  // there is a surface to draw there
    uint bits;   // of the cell the point is over
};

const Wet NO_SHEET = Wet(-1e30, 0.0, 0.0, 0.0, 0.0, 0.0, false, 0u);

// (the four cells last weighed: neighbouring voxels' are the same four)
ivec2 sheetQuadAt = ivec2(-1048576);
SheetCell sheetQuad[4];

// The sheet over the point `xz` (metres from the eye: x, z): the four
// cells about it weighed - four reads of the image, or none if the last
// point asked about lay among the same four, and a read of the map when a
// cell's tile is not the last one's. `fine`: as its voxels stand - the
// same over all of a voxel's column; else at the point itself, where a
// voxel is too small to see.
// (Far off the cell the point is in was taken as it is, one read for
// four. But how far a ray goes through the liquid is by how its depth
// differs from one place to another - sheet.comp - and from one cell to
// the next that is a step: a pond three hundred metres off was tinted in
// squares a metre across, four pixels each, 2.3/255 from the same pond in
// the tree where two pictures of that differ by 0.1.)
//
// Where a surface is drawn, and where the liquid is a film that only wets
// the ground it lies on, is whoever simulates the sheet's to say, cell by
// cell (`SheetTile::film`): liquid lying level - a pond, a lake - is
// drawn at any depth, its surface one plane and what of the ground stands
// under that plane under water to the last voxel of the shore; liquid
// running down a slope, from a voxel or so deep - its surface is the
// ground's own slope a little higher, and a surface and a ground that are
// two staircases of voxels a fraction of a voxel apart are by turns one
// over the other: a film of water drew itself on a hillside in stripes
// along the contours. Here, between a cell that is a film and one that is
// not, the line is drawn where the liquid is SHEET_THIN deep, the cells'
// depths weighed as their surfaces are - not along the cells' edges, in
// squares a metre across. (The pass decided all of it for itself once,
// from the depths and from how far apart the four surfaces stood, and
// the cells' bits went unread: what was simulated as a film and what was
// drawn as one were two rules, and they did not agree.)
Wet sheetAt(vec2 xz, bool fine) {
    Wet w = NO_SHEET;
    float cell = pc.sheetN.y;
    vec2 m = xz - pc.sheetMap.xy;
    // the middle of the voxel column the point is in, in cells from the
    // middle of the map's first cell: the four cells' middles about it
    vec2 g = (fine ? (floor(m / VOXEL_M) + 0.5) * VOXEL_M : m) / cell - 0.5;
    ivec2 base = ivec2(floor(g));
    vec2 f = g - vec2(base);
    if (base != sheetQuadAt) {
        sheetQuadAt = base;
        for (int i = 0; i < 4; i++) sheetQuad[i] = sheetCell(base + ivec2(i & 1, i >> 1));
    }
    // (the cell it is in has to have a surface: a sheet ends at a cell's
    // edge where the next has none - a fall's lip, the last tile armed)
    SheetCell in_ = sheetQuad[(f.x >= 0.5 ? 1 : 0) + (f.y >= 0.5 ? 2 : 0)];
    if (in_.top < -1e29) return w;
    float sum = 0.0, top = 0.0, deep = 0.0, lies = 0.0, own = 0.0, lo = 1e30, hi = -1e30;
    // (how far over what is drawn the liquid stands, a film counted as
    // under it and the rest as over it, whatever their depths - by a
    // quarter of a voxel at the least: at a cell's middle it is the cell's
    // own bit that decides)
    float over = 0.0, film = 0.0;
    for (int i = 0; i < 4; i++) {
        SheetCell s = sheetQuad[i];
        // (one with no surface says nothing of where this one's goes)
        if (s.top < -1e29) continue;
        float k = ((i & 1) != 0 ? f.x : 1.0 - f.x) * ((i >> 1) != 0 ? f.y : 1.0 - f.y);
        sum += k;
        top += k * s.top;
        deep += k * s.deep;
        if ((s.bits & SHEET_BANK) == 0u) lies += k * s.deep;
        if ((s.bits & (SHEET_HELD | SHEET_BANK)) == 0u) own += k * s.deep;
        if ((s.bits & SHEET_FILM) != 0u) {
            film += k;
            over += k * min(s.deep - SHEET_THIN, -0.25 * VOXEL_M);
        } else {
            over += k * max(s.deep - SHEET_THIN, 0.25 * VOXEL_M);
        }
        lo = min(lo, s.top);
        hi = max(hi, s.top);
    }
    // (to the voxel: the world's voxels begin at whole multiples of their
    // edge)
    w.top = floor(top / (sum * VOXEL_M) + 0.5) * VOXEL_M;
    w.deep = deep / sum;
    w.lies = lies / sum;
    w.own = own;
    w.slope = hi - lo;
    w.film = film / sum;
    w.drawn = over > 0.0;
    w.bits = in_.bits;
    return w;
}
