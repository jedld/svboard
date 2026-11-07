// Differential parity fixture: expression semantics.
//
// Covers the historical defect classes for language semantics:
// signed multiplication result width (LRM 11.4.1), signed/unsigned operand
// combinations, replication-based sign extension, replication inside a
// concatenation, sized signed literals, arithmetic vs logical shift,
// signed vs unsigned comparison, $signed casts with wider-context
// extension, and assignment truncation. Inputs arrive unsigned; the
// signed views are created inside the DUT so both engines see identical
// declarations. Independently authored for this repository.
module parity_expr (
    input  wire [7:0] au,
    input  wire [7:0] bu,
    output wire [15:0] mul_s,
    output wire [15:0] mul_u,
    output wire [7:0]  add8,
    output wire [15:0] add16,
    output wire [7:0]  sra,
    output wire [7:0]  shr,
    output wire [1:0]  lt,
    output wire [15:0] sext,
    output wire [15:0] repl,
    output wire [15:0] cast16,
    output wire [15:0] add_lit
);
    wire signed [7:0] as = au;
    wire signed [7:0] bs = bu;
    wire signed [15:0] neg = 16'shffb8;

    assign mul_s  = as * bs;                 // 8 x 8 signed -> 16-bit product
    assign mul_u  = au * bu;                 // unsigned product, same width
    assign add8   = as + bs;                 // result truncated to 8 bits
    assign add16  = {1'b0, au} + {1'b0, bu}; // zero-extended, no overflow
    assign sra    = as >>> 3;                // arithmetic shift keeps sign
    assign shr    = au >> 3;                 // logical shift
    assign lt     = {(as < bs), (au < bu)};  // signed vs unsigned compare
    assign sext   = {{8{au[7]}}, au};        // replication sign extension
    assign repl   = {au, {4{bu[3:0]}}};      // replication inside concat
    assign cast16 = $signed(au) - $signed(bs); // cast + wider LHS extension
    assign add_lit = sext + neg;             // signed sized literal mixed add
endmodule
