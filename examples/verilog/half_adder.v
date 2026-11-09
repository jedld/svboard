// Half adder written the old way: a non-ANSI port list, and the outputs driven by
// continuous assignments rather than by a procedural block. The commented-out line
// below is here because brace-matching inside a comment used to be parsed as code.
module half_adder(a, b, s, cout);
  input  wire a, b;
  output wire s, cout;

  assign s    = a ^ b;
  assign cout = a & b;

  // the one-line form, kept as a comment: {cout, s} = a + b;
endmodule
