# Round 8 trace

- Predictions preceded measurements. Copied the supplied helper source, compiled the copy, and preserved the original signed patched quiche executable in the output folder. Helper directories are read-only inputs.
- Wrote FINDINGS.md before running cells and append each completed comparison. The copied stress preflight rejects some cells under a short timestamp-age assertion. On capped Cubic it expects an emitted packet less than 25 ms old when the first data arrive after 30 ms. Replaced this as the coverage gate with actual packet scheduling and frame/offset observations in the extended fixture.
- Copied the existing 137,000-byte fixture bytes, the injected clock and the same paced link. The extended command uses both instrumented stacks and records fresh-stream rescue separately after the stock deadline.
