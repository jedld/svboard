// File-scope typedefs: these name types for every module in the compilation
// unit, which is what a shared header does.  `split_t` is also re-declared
// inside the top module, so the two layouts below distinguish which one a
// declaration actually resolved to.
typedef struct packed { logic [3:0] big; logic [0:0] bit0; } split_t;
typedef struct packed { logic [3:0] hi; logic [3:0] lo; } byte_t;
typedef logic [7:0] octet_t;

module gap_filesplit(input [3:0] x, input [1:0] z,
                     output [4:0] flat, output lowbit);
    split_t s;                    // the FILE-scope split_t: 4 + 1 = 5 bits
    always @* begin
        s.big  = x;
        s.bit0 = z[0];
    end
    assign flat   = { s.big, s.bit0 };   // the file-scope split: 4 bits then 1 bit
    assign lowbit = s.bit0;
endmodule

module parity_type_gaps(
    input clk, input rst, input [3:0] a, input [3:0] b, input en,
    output reg [7:0] y_octet, output reg [3:0] w_hi, output reg [3:0] w_lo,
    output reg [1:0] mode_q, output reg [3:0] p_flat, output reg [1:0] an_up,
    output reg [1:0] an_dn, output [4:0] sub_flat, output sub_bit);

    // A module-scope typedef of the same name, with a different field split:
    // 2 + 2 here against the 4 + 1 above.
    typedef struct packed { logic [1:0] s; logic [1:0] t; } split_t;

    byte_t   w;                                            // file-scope struct
    octet_t  o;                                            // file-scope alias
    split_t  p;                                            // module-scope split
    struct packed { logic [1:0] up; logic [1:0] dn; } anon; // inline anonymous
    enum logic [1:0] { OFF, RUN, HALT } mode;                // inline enum type
    // Its member names enter the enclosing scope, so a second inline enum with
    // the same members would be a redeclaration - which is what Icarus says.

    gap_filesplit u_sub(.x(a), .z(b[1:0]), .flat(sub_flat), .lowbit(sub_bit));

    always @* begin
        w.hi    = a;
        w.lo    = a ^ b;
        o       = { w.lo, w.hi };
        p.s     = en ? a[1:0] : b[1:0];
        p.t     = a[1:0] & b[1:0];
        anon.up = p.s ^ p.t;
        anon.dn = p.s & ~p.t;
        // A member constant assigns to an enum variable without a cast; the
        // ternary form would produce the base type and need one.
        if (en) mode = RUN; else mode = HALT;
    end

    always @(posedge clk) begin
        if (rst) begin
            y_octet <= 8'h00; w_hi <= 4'h0; w_lo <= 4'h0;
            mode_q  <= 2'd0;  p_flat <= 4'h0;
            an_up   <= 2'd0;  an_dn  <= 2'd0;
        end else begin
            y_octet <= o;
            w_hi    <= w.hi;
            w_lo    <= w.lo;
            mode_q  <= { mode }; // an enum value into a plain vector: Icarus
                                             // demands an explicit structural cast
            p_flat  <= { p.s, p.t };   // the module-scope split: 2 bits then 2 bits
            an_up   <= anon.up;
            an_dn   <= anon.dn;
        end
    end
endmodule
