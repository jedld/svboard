# Example designs fetched from public GitHub repositories (see README).
# Load a single one in the GUI, or pass this whole list to --check to
# load the mux16 hierarchy. The two mux4 definitions conflict; the one used
# by mux16 is listed first. Several other modules are independent roots.
# The `upstream/` sources are not svboard's: see examples/upstream/PROVENANCE.md.
# They are here to test the front end against Verilog nobody wrote for us.
upstream/half_adder.v
upstream/full_adder.v
upstream/16by1_hier.v
upstream/4by1.v
upstream/2by4.v
upstream/counter.v
cntclk.v
upstream/onehzclk.v
upstream/DFlipFlop.v
upstream/Johnson.v
upstream/RippleUp.v
upstream/tlfsm.v
