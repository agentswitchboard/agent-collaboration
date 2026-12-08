# Predictions before the streaming-rate experiment

- INFERRED. At 2 pieces/s the renderer should be near the idle distribution. At 47 pieces/s normal held actions should remain responsive, but tail latency may increase during markdown layout.
- INFERRED. At 363 pieces/s and 2,000/s bursts, per-event reducer and text allocation can dominate a frame. A long last message and growing tool response will amplify this because the rendered text is reconsidered repeatedly.
- INFERRED. Coalescing contiguous deltas for the same part at 16 ms should remove much event work with a small additional display wait. At 50 or 100 ms the coalescing wait will be visible in stream cadence, although final text should match precisely.
- INFERRED. A phone-like delivery stall is distinct from source generation: the UI should stay responsive during silence, then may stall during the arrival clump. Delivering batched deltas in order should reduce that load.
- INFERRED. Escape should remain immediate if the action crosses the shim independently of text batches; flush boundaries must not permit text after the final execution fact.
- INFERRED. A 200 KB growing answer differs from a short stream: even batching may not fix repeated markdown parse/layout of the entire accumulated part. Measure that case separately.
