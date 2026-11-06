`timescale 10ns/1ns
module included; endmodule
`ifdef ACTIVE_SCALE
`timescale 100ps/10ps
`else
`timescale 1s/1s
`endif
