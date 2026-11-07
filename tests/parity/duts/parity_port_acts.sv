// Port-connection shapes the matrix did not cover: an output port driving a part
// select, a single-bit register, a memory element and a packed-struct field of the
// parent.  Icarus is the reference for every one of them.
module pr_acts_src(input clk, input rst, input [3:0] d,
              output reg [3:0] q4, output reg [1:0] q2,
              output reg q1, output reg [3:0] qm);
    always @(posedge clk) begin
        if (rst) begin
            q4 <= 4'h0; q2 <= 2'b00; q1 <= 1'b0; qm <= 4'h0;
        end else begin
            q4 <= d;
            q2 <= d[3:2];
            q1 <= d[0];
            qm <= ~d;
        end
    end
endmodule

module parity_port_acts(input clk, input rst, input [3:0] d, input [1:0] ix,
          output [7:0] bus, output q1_obs, output [3:0] memobs,
          output [3:0] f_hi, output f1_obs, output [3:0] d2_obs);
    wire [7:0] b;   // driven in three pieces: two port connections plus the
                 // two bits nothing drives through a port
    reg c1;
    struct packed { logic [3:0] hi; logic [3:0] lo; } st;
    // An output port actual has to be net addressable, so the array the instance
    // writes is a net array; Icarus rejects a procedural `initial` write to it
    // ("unable to assign words of unresolved wire array"), so the untouched
    // elements are given values by continuous assignment instead.
    wire [3:0] mem [0:3];
    assign mem[0] = 4'h1;
    assign mem[1] = 4'h2;
    assign mem[3] = 4'h4;
    wire w1;

    pr_acts_src u1(.clk(clk), .rst(rst), .d(d),
              .q4(b[7:4]),        // output port -> part select of a parent reg
              .q2(b[1:0]),        // narrower output into another part select
              .q1(c1),            // output port -> plain one-bit reg
              .qm(mem[2]));       // output port -> a memory element with a CONSTANT index:
                              // Icarus rejects a variable index here, and the
                              // spec agrees - an output actual must be a constant-
                              // selectable lvalue
    pr_acts_src u2(.clk(clk), .rst(rst), .d(d ^ 4'hF),
              .q4(st.hi),         // output port -> a field of an inline struct
              .q2(st.lo[3:2]),    // output port -> a part select of a struct field
              .q1(w1),
              .qm());             // output deliberately left unconnected

    assign b[3:2] = 2'b10;    // the bits no port connection reaches

    assign bus    = b;
    assign q1_obs = c1;
    assign memobs   = mem[ix];  // variable-index read on the parent side: ix=2 is the
                              // element u1 writes through its port connection
    assign f_hi   = st.hi;
    assign f1_obs = w1;
    assign d2_obs = d ^ 4'hF;

    // No procedural write to a struct field here: Icarus reports
    // `st.lo` as an unresolved member select for an inline anonymous struct
    // variable, so the instance-driven field writes above are what this fixture
    // exercises.
        // Icarus refuses a non-blocking assignment to a part select of a struct
        // field (`st.lo[1:0] <= ...`)
endmodule
