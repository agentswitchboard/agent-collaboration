//! Declare closed Person wire records and unions from one field list each.
//!
//! The exported shape is camelCase with unknown fields refused, and is
//! described to JSON Schema and, under `wire-export`, to Specta. Decoding
//! accepts only the named-map form: Serde's derived decoders also accept a JSON
//! array for structs and internally tagged enums. A field marked
//! `=> "Option::deserialize"` must be present, even when null, and JSON Schema
//! and TypeScript both describe it as required. A record that
//! names `check = path;` is refused on decode when that cross-field check fails.

/// `schemars(required)` describes an `Option` as the bare value. The key must be there, but null
/// is one of its values.
pub(crate) fn also_null(schema: &mut schemars::Schema) {
    let value = std::mem::take(schema);
    *schema = schemars::json_schema!({ "anyOf": [value, { "type": "null" }] });
}

macro_rules! person_wire_record {
    (
        $(check = $check:path;)?
        $(#[$attribute:meta])*
        pub struct $record:ident {
            $($(#[$field_attribute:meta])* pub $field:ident: $field_type:ty $(=> $field_decoder:literal)?),* $(,)?
        }
    ) => {
        $(#[$attribute])*
        #[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, schemars::JsonSchema)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        #[cfg_attr(
            all(feature = "wire-export", not(target_arch = "wasm32")),
            derive(specta::Type)
        )]
        pub struct $record {
            $(
                $(#[$field_attribute])*
                $(
                    #[serde(deserialize_with = $field_decoder)]
                    #[schemars(required, transform = crate::person_link_rpc::person_wire_codec::also_null)]
                    #[cfg_attr(
                        all(feature = "wire-export", not(target_arch = "wasm32")),
                        specta(type = $field_type)
                    )]
                )?
                pub $field: $field_type
            ),*
        }

        impl<'de> serde::Deserialize<'de> for $record {
            fn deserialize<Input: serde::Deserializer<'de>>(
                input: Input,
            ) -> Result<Self, Input::Error> {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase", deny_unknown_fields)]
                struct NamedFields {
                    $($(#[serde(deserialize_with = $field_decoder)])? $field: $field_type),*
                }
                let fields: NamedFields = approval_request_protocol::decode_named_map(input)?;
                let record = Self { $($field: fields.$field),* };
                $($check(&record).map_err(<Input::Error as serde::de::Error>::custom)?;)?
                Ok(record)
            }
        }
    };
}
pub(crate) use person_wire_record;

macro_rules! person_wire_union {
    (
        tag = $tag:literal;
        $(#[$attribute:meta])*
        pub enum $union:ident $(<$($parameter:ident),+>)? {
            $(
                $(#[$variant_attribute:meta])*
                $variant:ident {
                    $($(#[$field_attribute:meta])* $field:ident: $field_type:ty $(=> $field_decoder:literal)?),* $(,)?
                }
            ),+ $(,)?
        }
    ) => {
        $(#[$attribute])*
        #[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, schemars::JsonSchema)]
        #[serde(
            tag = $tag,
            rename_all = "camelCase",
            rename_all_fields = "camelCase",
            deny_unknown_fields
        )]
        #[cfg_attr(
            all(feature = "wire-export", not(target_arch = "wasm32")),
            derive(specta::Type)
        )]
        pub enum $union $(<$($parameter),+>)? {
            $(
                $(#[$variant_attribute])*
                $variant {
                    $(
                        $(#[$field_attribute])*
                        $(
                            #[serde(deserialize_with = $field_decoder)]
                            #[schemars(required, transform = crate::person_link_rpc::person_wire_codec::also_null)]
                            #[cfg_attr(
                                all(feature = "wire-export", not(target_arch = "wasm32")),
                                specta(type = $field_type)
                            )]
                        )?
                        $field: $field_type
                    ),*
                }
            ),+
        }

        impl<'de $(, $($parameter: serde::Deserialize<'de>),+)?> serde::Deserialize<'de>
            for $union $(<$($parameter),+>)?
        {
            fn deserialize<Input: serde::Deserializer<'de>>(
                input: Input,
            ) -> Result<Self, Input::Error> {
                #[derive(serde::Deserialize)]
                #[serde(
                    tag = $tag,
                    rename_all = "camelCase",
                    rename_all_fields = "camelCase",
                    deny_unknown_fields
                )]
                enum NamedArms $(<$($parameter),+>)? {
                    $($variant {
                        $($(#[serde(deserialize_with = $field_decoder)])? $field: $field_type),*
                    }),+
                }
                Ok(
                    match approval_request_protocol::decode_named_map::<
                        NamedArms $(<$($parameter),+>)?,
                        _,
                    >(input)? {
                        $(NamedArms::$variant { $($field),* } => Self::$variant { $($field),* }),+
                    },
                )
            }
        }
    };
}
pub(crate) use person_wire_union;
