// Differential parity fixture: bit selects, part selects, arrays, structs.
//
// Covers nested packed-dimension element selects and element ranges,
// indexed partial selects (+: and -:) on the flattened packed vector, an
// unpacked array written through a procedural loop index and read by port
// index (the historical multidimensional-packed-access and packed-struct
// defect classes). Icarus 12 rejects nested packed dimensions in an ANSI
// port list, so the packed view is an internal wire assigned from a flat
// 32-bit port. Structs stay local variables: Icarus reads them, the
// fields are recombined into ordinary wire outputs. Storage in cells[] is
// uninitialized until the first commit edge; the first two cell_v samples
// are declared fixture exclusions (see manifest), never silent omissions.
// No initial blocks: svboard ignores them with a diagnostic while Icarus
// would execute them, so all storage is commit-driven.
// Independently authored for this repository.
module parity_select (
    input  wire clk,
    input  wire [31:0] nib_flat,
    input  wire [1:0]  idx,
    input  wire [7:0]  data,
    input  wire [1:0]  cidx,
    input  wire        commit,
    output wire [31:0] flat,
    output wire [31:0] elems,
    output wire [31:0] ranges,
    output wire [31:0] parts,
    output reg  [7:0]  cell_v,
    // `cell_v` is read from `cells[cidx]`; `cell` is an Icarus keyword, so
    // the select port is `cidx`.
    output wire [7:0]  sum
);
    // nested packed view of the flat input
    wire [3:0][7:0] nib;
    assign nib = nib_flat;

    // nested packed selects and element ranges
    assign elems  = {nib[3], nib[2], nib[1], nib[0]};
    assign ranges = {nib[3][3:0], nib[2][7:4], nib[1][3:0], nib[0][7:4]};
    // flat bit view of the same storage
    assign flat   = nib;
    // indexed partial selects (+: and -:) on the flattened packed vector;
    // idx*8 spans the four byte groups (bases 0, 8, 16, 24)
    assign parts  = {nib_flat[idx*8 +: 8], nib_flat[7 -: 8], nib_flat[11 +: 8], nib_flat[23 -: 8]};

    // unpacked array written through a procedural loop variable, read by port
    reg [7:0] cells [0:3];
    always @(posedge clk) begin
        if (commit) begin
            int i;
            for (i = 0; i < 4; i = i + 1)
                cells[i] <= data ^ (i * 8'h11);
        end
    end
    always @* cell_v = cells[cidx];

    // packed struct (module-local typedef: the documented supported form):
    // fields computed from the packed view and summed
    typedef struct packed { logic [3:0] hi; logic [3:0] lo; } pair_t;
    pair_t s;
    assign s = {nib[0][3:0], nib[1][7:4]};
    assign sum = s.hi + s.lo + nib[2][7:4] + nib[3][3:0];
endmodule
