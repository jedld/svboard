// Full adder as primitives and wire nets: three gate instances and a fourth whose output
// is a port. Nothing here is behavioural — the elaborator has to build a real netlist,
// name the intermediate wires, and read the values back through them.
module full_adder(a, b, c_in, sum, c_out);
  input  a, b, c_in;
  output sum, c_out;

  wire first_sum;
  wire first_carry;
  wire second_carry;

  xor  bit_sum  (first_sum,   a, b);
  and  bit_keep (first_carry, a, b);

  xor  out_sum   (sum,          first_sum, c_in);
  and  out_carry (second_carry, first_sum, c_in);

  or   carry_out (c_out, first_carry, second_carry);
endmodule
