//! Schema constraints for strict JSON request objects.

use utoipa::{
    ToSchema,
    openapi::{RefOr, Schema, schema::AdditionalProperties},
};

/// Close the object in a request DTO's single untagged enum variant.
///
/// Utoipa 5 omits the enum's Serde unknown-field restriction when it generates
/// the variant schema. The optional minimum is applied directly because the
/// derive emits the wrong property-count keyword for a variant minimum.
///
/// # Panics
///
/// Panics if the DTO no longer derives a single inline object variant.
pub(super) fn strict_object<T: ToSchema>(minimum_properties: Option<usize>) -> RefOr<Schema> {
    let mut schema = T::schema();
    if let RefOr::T(Schema::OneOf(choice)) = &mut schema
        && let [RefOr::T(Schema::Object(object))] = choice.items.as_mut_slice()
    {
        object.additional_properties = Some(Box::new(AdditionalProperties::FreeForm(false)));
        object.min_properties = minimum_properties;
        return schema;
    }
    panic!("{} must derive one inline object variant", T::name());
}
