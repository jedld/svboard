module logic4_reference_tb;
    reg a, b, c;
    reg signed [1:0] vec_a;
    reg [1:0] vec_b;
    reg signed [3:0] extended;
    reg edge_signal;
    integer i, j, k;
    integer pos_count, neg_count;
    wire resolved;

    assign resolved = a;
    assign resolved = b;
    assign resolved = c;

    always @(posedge edge_signal) pos_count = pos_count + 1;
    always @(negedge edge_signal) neg_count = neg_count + 1;

    function automatic value(input integer n);
        case (n)
            0: value = 1'b0;
            1: value = 1'b1;
            2: value = 1'bx;
            3: value = 1'bz;
        endcase
    endfunction

    initial begin
        pos_count = 0;
        neg_count = 0;
        for (i = 0; i < 4; i = i + 1)
            for (j = 0; j < 4; j = j + 1)
                for (k = 0; k < 4; k = k + 1) begin
                    a = value(i); b = value(j); c = value(k);
                    #1;
                    $display("BITS %0d %0d %0d %b%b%b%b%b%b",
                        i, j, k, ~a, a & b, a | b, a ^ b, a ? b : c, resolved);
                end
        for (i = 0; i < 4; i = i + 1)
            for (j = 0; j < 4; j = j + 1) begin
                edge_signal = value(i);
                #1;
                pos_count = 0;
                neg_count = 0;
                edge_signal = value(j);
                #1;
                $display("EDGE %0d %0d %0d %0d", i, j, pos_count, neg_count);
            end
        for (i = 0; i < 16; i = i + 1)
            for (j = 0; j < 16; j = j + 1) begin
                vec_a = {value(i / 4), value(i % 4)};
                vec_b = {value(j / 4), value(j % 4)};
                extended = vec_a;
                #1;
                $display("VEC %0d %0d %b %b", i, j, vec_a == vec_b, extended);
            end
        $finish(0);
    end
endmodule
