// Differential parity fixture: elaboration (parameters, generate, hierarchy).
//
// Top defaults WIDTH to 16 and LANES to 2; the fixture manifest overrides
// them with parameter expressions, including a derived default
// (DERIVED = LANES + 1) that must evaluate in the module's own parameter
// scope — the historical "parameter default references a same-module
// parameter" defect class. A generate-for instantiates byte-reversal
// children: lane 0 by positional ports, the rest by named ports with a
// parameter expression. A generate-if adds a parity-reduction output only
// when DERIVED is greater than LANES (if inside the same generate region,
// a form both engines accept). Port names and widths are checked by the
// harness before any value comparison. Icarus 12 rejects a nested for
// generate inside an if generate, so parity_swap's loop is unconditional
// and its width is constrained to multiples of 8 by the manifest.
// Independently authored for this repository.

module parity_swap #(parameter WIDTH = 16)(
    input  wire [WIDTH-1:0] in,
    output wire [WIDTH-1:0] out
);
    genvar g;
    generate
        for (g = 0; g < WIDTH/8; g = g + 1) begin : bswap
            assign out[g*8 +: 8] = in[(WIDTH/8-1-g)*8 +: 8];
        end
    endgenerate
endmodule

module parity_elab #(
    parameter WIDTH   = 16,
    parameter LANES   = 2,
    parameter DERIVED = LANES + 1
)(
    input  wire [WIDTH*LANES-1:0] bus,
    output wire [WIDTH*LANES-1:0] swapped,
    output wire [WIDTH-1:0]       tail_xor,
    output wire                   reduced
);
    genvar i;
    generate
        for (i = 0; i < LANES; i = i + 1) begin : lane
            if (i == 0) begin : gpos
                // positional port connection
                parity_swap #(WIDTH) u(bus[i*WIDTH +: WIDTH], swapped[i*WIDTH +: WIDTH]);
            end else begin : gnamed
                // named ports with a parameter expression override
                parity_swap #(.WIDTH(WIDTH + 0)) u(.in(bus[i*WIDTH +: WIDTH]), .out(swapped[i*WIDTH +: WIDTH]));
            end
        end
        if (DERIVED > LANES) begin : gextra
            assign reduced = ^swapped;
        end else begin : gnone
            assign reduced = 1'b0;
        end
    endgenerate
    assign tail_xor = bus[WIDTH-1:0] ^ swapped[WIDTH-1:0];
endmodule
