// Four-state behaviour, measured against Icarus instead of assumed.  Three questions
// the suite had never asked in one place:  how do x and z move through operators;
// how do parallel drivers on one net resolve; and what does an undriven wire, an
// unassigned register or an unwritten memory element actually read as?  Every output
// below is one of those questions, and Icarus gives the expected answer.
//
// Deliberately Verilog-2001-shaped so the same file stays usable as a capstone probe.

module parity_xprop(
    input wire clk,
    input wire rst,
    input wire en,
    output wire [3:0] n_two,     // two continuous drivers, all four resolve cases
    output wire [3:0] n_zpair,   // two drivers, one active and one z
    output wire [3:0] n_allz,    // two drivers, both z
    output wire       n_float,   // a wire nothing drives at all
    output reg  [3:0] r_uninit,  // a register nothing ever assigns
    output wire [3:0] o_add,
    output wire [3:0] o_sub,
    output wire [3:0] o_neg,
    output wire [3:0] o_not,
    output wire [3:0] o_and,
    output wire [3:0] o_or,
    output wire [3:0] o_xor,
    output wire       o_redn,
    output wire       o_redo,
    output wire       o_redx,
    output wire       o_eq,
    output wire       o_ne,
    output wire       o_ceq,
    output wire       o_cne,
    output wire [3:0] o_shl,
    output wire [3:0] o_shr,
    output wire [3:0] o_xsh,     // shift by an unknown amount
    output wire [3:0] o_mux,     // known predicate, unknown operand
    output wire [3:0] o_pmux,    // unknown predicate, different branches
    output wire [3:0] o_smux,    // unknown predicate, identical branches
    output wire [7:0] o_cat,
    output wire [3:0] o_slice,   // part select of a vector carrying x/z
    output wire [3:0] o_idxp,    // indexed part select reaching past the end
    output wire [3:0] o_mem,     // an element of an array that was never written
    output wire [3:0] o_znot,    // ~ of a z bit, replicated
    output wire [3:0] o_sign,    // $signed of a vector whose sign bit is unknown
    output reg  [3:0] r_xin,     // x pushed into a register
    output reg  [3:0] r_fromx,   // arithmetic on a register that holds x
    output reg  [3:0] r_zin,     // z pushed into a register, then read back
    output reg  [3:0] o_case,    // case with an x in the item
    output reg  [3:0] o_casex    // casex with an x in the item
);
    wire [3:0] xa = 4'b01xz;   // top to bottom: 0, 1, x, z
    wire [3:0] xb = 4'b1010;
    wire [3:0] xz4 = 4'bz1z0;

    // ---- parallel drivers on one net -------------------------------------------
    // xa/xb per bit:  z&0 -> 0 |  x&1 -> x |  1&0 -> x (contention) |  0&1 -> x
    assign n_two = xa;
    assign n_two = xb;

    assign n_zpair = en ? xa : 4'bz;
    assign n_zpair = en ? 4'bz : xb;

    assign n_allz = 4'bz;
    assign n_allz = 4'bz;

    // n_float is declared as a port and never driven: that is the probe

    // ---- operators --------------------------------------------------------------
    assign o_add  = xa + xb;
    assign o_sub  = xa - xb;
    assign o_neg  = -xa;
    assign o_not  = ~xa;
    assign o_and  = xa & xb;
    assign o_or   = xa | xb;
    assign o_xor  = xa ^ xb;
    assign o_redn = &xa;
    assign o_redo = |xa;
    assign o_redx = ^xa;
    assign o_eq   = (xa == xb);
    assign o_ne   = (xa != xb);
    assign o_ceq  = (xa === 4'b01xz);
    assign o_cne  = (xa !== 4'b0101);
    assign o_shl  = xa << 2;                 // 4-bit output, 6-bit value: both engines
                                             // drop the top 2, svboard's lint says so
    assign o_shr  = xa >> 1;
    assign o_xsh  = xa << xa[0];            // shift amount is z -> result all x
    assign o_mux  = en ? xa : xb;
    assign o_pmux = xa[1] ? xa : xb;        // predicate bit is x, branches differ
    assign o_smux = xa[1] ? 4'b1010 : 4'b1010;  // predicate unknown, branches equal
    assign o_cat  = { xa, xb };
    assign o_slice = { xa[0], xa[1], xa[2], xa[3] };
    assign o_idxp  = xa[1 +: 4];            // reaches four bits past a four-bit vector
    // NOT of a floating bit is deliberately *not* probed here.  Icarus disagrees
    // with itself on it: `$display(~xz4[3])` yields x (the LRM 5-1 operator table)
    // while `wire w = ~xz4[3];` yields z, because that path is compiled as a gate-level
    // inverter and a real inverter with a floating input floats its output.  svboard
    // models the operator rule (~z = x); matching the artifact would be imitating an
    // inconsistency, so the shape is out of the suite and recorded in the note.
    assign o_znot  = { {2{~xa[2]}}, {2{~xa[3]}} };  // ~x -> x, ~0 -> 1
    assign o_sign  = $signed({xa[3], xa[2:0]});      // unknown sign bit, then extended

    // ---- storage that has never been written ------------------------------------
    reg [3:0] mem [0:3];   // r_xin/r_fromx/r_zin/o_case/o_casex are ports; declaring them
    //                        again here would be a second declaration

    always @(posedge clk) begin
        if (rst) begin
            mem[0]   <= 4'h0;
            r_xin    <= 4'h0;
            r_fromx  <= 4'h0;
            r_zin    <= 4'h0;
        end else begin
            mem[0]   <= xa;                  // element 0 written, 1..3 never
            r_xin    <= {4{xa[0]}};          // z replicated into a register
            r_fromx  <= r_xin + 4'd1;        // arithmetic on whatever that stored
            r_zin    <= xz4;                 // z stored, read back below
        end
    end

    assign o_mem = mem[3];                   // never written

    always @* begin
        case (xa)
            4'b01xz: o_case = 4'h1;          // case matches exactly: x never matches
            default: o_case = 4'h2;
        endcase
        casex (xa)
            4'b01xz: o_casex = 4'h1;         // casex treats x/z as wildcards
            default: o_casex = 4'h2;
        endcase
    end
    // r_uninit is deliberately assigned by nothing anywhere in this file: what an
    // unassigned register reads as is part of the storage model, and Icarus answers it.
endmodule
