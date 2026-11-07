// Differential parity fixture: packed multiport synchronous memory.
//
// Reproduces the historical "packed bit_off double-counted elem_w" defect
// class independently: four read lanes feed a nested packed wire vector
// ([3:0][23:0]), exercising per-lane packed-element offsets, an unpacked
// storage array, simultaneous read/write on the same address (pre-edge
// old data, post-edge new data through the nonblocking batch), and
// writes to one address while other lanes read different addresses.
// Independently authored for this repository.
module parity_mp_mem #(
    parameter DEPTH = 8,
    parameter DW = 24
)(
    input  wire clk,
    input  wire we,
    input  wire [2:0] waddr,
    input  wire [DW-1:0] din,
    input  wire [11:0] raddr, // four 3-bit lane addresses, lane 0 LSB-ward
    output wire [4*DW-1:0] dout
);
    reg [DW-1:0] mem [0:DEPTH-1];

    always @(posedge clk)
        if (we) mem[waddr] <= din;

    wire [3:0][DW-1:0] lanes;
    assign lanes[0] = mem[raddr[0*3 +: 3]];
    assign lanes[1] = mem[raddr[1*3 +: 3]];
    assign lanes[2] = mem[raddr[2*3 +: 3]];
    assign lanes[3] = mem[raddr[3*3 +: 3]];
    assign dout = lanes;
endmodule
