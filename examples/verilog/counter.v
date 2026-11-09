// A parameterised two-mode counter: a parameter used in port widths, an inout bus that is
// released to z when it is not driving, two event expressions in one sensitivity list,
// tasks called from inside a `case`, and `#1` on the assignments.
//
// The delays are not decoration — they are what the file is here for. svboard simulates in
// cycles, so it warns that procedural delays are ignored; the parity test then compares the
// warning-carrying result against Icarus anyway, which is the honest way to keep a
// documented limitation from becoming an undocumented one.
module counter #(
  parameter WIDTH = 16
) (
  inout  wire [WIDTH-1:0] io_value,
  output reg                o_match,
  input  wire               i_clk,
  input  wire               i_rst_n,
  input  wire               i_restart,
  input  wire [1:0]         i_setup
);
  reg [WIDTH-1:0] value;
  reg [WIDTH-1:0] limit;
  reg             down;

  assign io_value = (i_setup == 2'b00) ? value : { WIDTH{1'bz} };

  always @(posedge i_clk or negedge i_rst_n) begin
    if (!i_rst_n) begin
      value   <= #1 { WIDTH{1'b0} };
      limit   <= #1 { WIDTH{1'b1} };
      down    <= #1 1'b0;
      o_match <= #1 1'b0;
    end else begin
      o_match <= #1 1'b0;
      case (i_setup)
        2'b11: begin
          down  <= #1 1'b1;
          value <= #1 io_value;
          limit <= #1 io_value;
        end
        2'b10: begin
          down  <= #1 1'b0;
          value <= #1 { WIDTH{1'b0} };
          limit <= #1 io_value;
        end
        default: begin
          if (i_restart) begin
            rewind();
          end else if (value == limit) begin
            o_match <= #1 1'b1;
            rewind();
          end else begin
            step();
          end
        end
      endcase
    end
  end

  task step;
    begin
      if (down) value <= #1 value - 1'b1;
      else      value <= #1 value + 1'b1;
    end
  endtask

  task rewind;
    begin
      if (down) value <= #1 { WIDTH{1'b1} };
      else      value <= #1 { WIDTH{1'b0} };
    end
  endtask
endmodule
