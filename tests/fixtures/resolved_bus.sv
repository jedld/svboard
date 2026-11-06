module resolved_bus(
    input en_a, input val_a, input en_b, input val_b,
    output wire bus_value
);
    assign bus_value = en_a ? val_a : 1'bz;
    assign bus_value = en_b ? val_b : 1'bz;
endmodule
