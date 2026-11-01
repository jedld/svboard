// Small combinational ALU wrapped by a registered result stage.
module alu_core (
    input  logic [7:0] a,
    input  logic [7:0] b,
    input  logic [2:0] op,
    output logic [7:0] y,
    output logic       zero
);
    always_comb begin
        case (op)
            3'd0:    y = a + b;
            3'd1:    y = a - b;
            3'd2:    y = a & b;
            3'd3:    y = a | b;
            3'd4:    y = a ^ b;
            3'd5:    y = a << b[2:0];
            3'd6:    y = a >> b[2:0];
            default: y = (a < b) ? 8'd1 : 8'd0;
        endcase
        zero = (y == 8'd0);
    end
endmodule

module alu_top (
    input  logic       clk,
    input  logic       nrst,
    input  logic [7:0] a,
    input  logic [7:0] b,
    input  logic [2:0] op,
    output logic [7:0] result,   // registered: appears one cycle after inputs
    output logic       zero_q
);
    logic [7:0] y;
    logic       z;
    alu_core u_alu (.a(a), .b(b), .op(op), .y(y), .zero(z));
    always_ff @(posedge clk) begin
        if (!nrst) begin result <= 8'd0; zero_q <= 1'b1; end
        else       begin result <= y;    zero_q <= z;    end
    end
endmodule
