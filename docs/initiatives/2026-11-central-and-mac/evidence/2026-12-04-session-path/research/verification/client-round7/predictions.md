# Predictions before source reads or round-seven runs

- INFERRED — A transport chunk may split a UTF-8 scalar if one streaming decoder owns reassembly. An event delta is already text. Decoding each staged chunk independently will corrupt characters. A valid scalar boundary can still split a grapheme and briefly change the rendered prefix.
- INFERRED — The page fence will preserve order for a large item, but copying, decoding, parsing, reconciliation and rendering may extend its hold. An oversized first row can break a nominal page-byte budget even with a low row limit.
- INFERRED — Large tool metadata and streamed output may take different UI paths. A partly received attachment may need a stable placeholder or retrievable reference, while a partially parsed diff or binary body must wait for enough framing and validation.
- INFERRED — Open reasoning across repeated cuts is more likely to expose the upstream empty-part behavior than steady nonempty text. Many small tool calls will stress one ordered batch differently from one large payload.
- INFERRED — Cold 5,000-row cost depends on what the app gives its first page. A normal bounded newest view and an eager whole-history fold should have very different startup and main-thread costs.
