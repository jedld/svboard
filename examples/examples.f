# Plain Verilog-2001 samples plus the Python-era designs. Load a single one in the GUI,
# or pass this whole list to --check to load the mux16 hierarchy: the two `mux4`
# definitions in verilog/ are unrelated to each other, and the one mux16 uses is listed
# first. Several other modules are independent roots.
#
# The `verilog/` sources are svboard's own — written from the interface of borrowed Verilog
# whose provenance could not be settled, to keep testing the front end against syntax
# nobody designed for svboard. See examples/verilog/README.md.
verilog/half_adder.v
verilog/full_adder.v
verilog/16by1_hier.v
verilog/4by1.v
verilog/2by4.v
verilog/counter.v
cntclk.v
verilog/onehzclk.v
verilog/DFlipFlop.v
verilog/Johnson.v
verilog/RippleUp.v
verilog/tlfsm.v
