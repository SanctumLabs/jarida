use crate::domain::access::entities::publisher_profile::{Change, ProfileChanges};
use crate::domain::access::values::{
    Country, CountryError, DisplayName, DisplayNameError, LegalName, LegalNameError, Organisation,
    OrganisationError, PostalAddress, PostalAddressError, PublisherDescription,
    PublisherDescriptionError, Website, WebsiteError,
};
use serde::{Deserialize, Deserializer};
use thiserror::Error;

/// The body of an edit to the caller's Publisher Profile. A field left out is kept. `null`
/// clears `organisation`, `website` or `country`; the other fields (`postal_address` among them)
/// can be replaced but not cleared.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct UpdateProfileRequestDto {
    #[serde(default, deserialize_with = "present")]
    display_name: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    legal_name: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    organisation: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    website: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    description: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    country: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    postal_address: Option<Option<String>>,
}

/// A field that is in the body, `null` or not: `Some(None)` for `null`. A field that is not in
/// the body is left to `default`, `None`.
fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ParseUpdateProfileHttpRequestError {
    /// A required field was sent as `null`.
    #[error("{0} cannot be cleared")]
    Required(&'static str),

    #[error(transparent)]
    DisplayName(#[from] DisplayNameError),

    #[error(transparent)]
    LegalName(#[from] LegalNameError),

    #[error(transparent)]
    Organisation(#[from] OrganisationError),

    #[error(transparent)]
    Website(#[from] WebsiteError),

    #[error(transparent)]
    Description(#[from] PublisherDescriptionError),

    #[error(transparent)]
    Country(#[from] CountryError),

    #[error(transparent)]
    PostalAddress(#[from] PostalAddressError),
}

/// A field that can be replaced but not cleared.
fn replace<T, E>(
    name: &'static str,
    field: &Option<Option<String>>,
    parse: impl Fn(&str) -> Result<T, E>,
) -> Result<Option<T>, ParseUpdateProfileHttpRequestError>
where
    ParseUpdateProfileHttpRequestError: From<E>,
{
    match field {
        None => Ok(None),
        Some(None) => Err(ParseUpdateProfileHttpRequestError::Required(name)),
        Some(Some(raw)) => Ok(Some(parse(raw)?)),
    }
}

/// A field that can be replaced or cleared.
fn change<T, E>(
    field: &Option<Option<String>>,
    parse: impl Fn(&str) -> Result<T, E>,
) -> Result<Change<T>, ParseUpdateProfileHttpRequestError>
where
    ParseUpdateProfileHttpRequestError: From<E>,
{
    match field {
        None => Ok(Change::Keep),
        Some(None) => Ok(Change::Clear),
        Some(Some(raw)) => Ok(Change::Set(parse(raw)?)),
    }
}

impl UpdateProfileRequestDto {
    /// Converts the HTTP request body into the domain's changes.
    pub fn try_into_domain(&self) -> Result<ProfileChanges, ParseUpdateProfileHttpRequestError> {
        Ok(ProfileChanges {
            display_name: replace("display_name", &self.display_name, DisplayName::new)?,
            legal_name: replace("legal_name", &self.legal_name, LegalName::new)?,
            organisation: change(&self.organisation, Organisation::new)?,
            website: change(&self.website, Website::new)?,
            description: replace("description", &self.description, PublisherDescription::new)?,
            country: change(&self.country, Country::new)?,
            postal_address: replace("postal_address", &self.postal_address, PostalAddress::new)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{ParseUpdateProfileHttpRequestError, UpdateProfileRequestDto};
    use crate::domain::access::entities::publisher_profile::{Change, ProfileChanges};
    use crate::domain::access::values::{Country, LegalName, PostalAddress};

    fn parse(body: &str) -> Result<ProfileChanges, ParseUpdateProfileHttpRequestError> {
        serde_json::from_str::<UpdateProfileRequestDto>(body)
            .unwrap()
            .try_into_domain()
    }

    #[test]
    fn a_field_left_out_is_kept() {
        assert_eq!(parse("{}").unwrap(), ProfileChanges::default());
    }

    #[test]
    fn a_field_given_is_set() {
        let changes = parse(r#"{"legal_name": "Ada Lovelace", "country": "GB"}"#).unwrap();

        assert_eq!(
            changes.legal_name,
            Some(LegalName::new("Ada Lovelace").unwrap())
        );
        assert_eq!(changes.country, Change::Set(Country::new("GB").unwrap()));
    }

    #[test]
    fn a_postal_address_given_is_set() {
        let changes = parse(r#"{"postal_address": "1 Ngong Road\nNairobi"}"#).unwrap();

        assert_eq!(
            changes.postal_address,
            Some(PostalAddress::new("1 Ngong Road\nNairobi").unwrap())
        );
    }

    #[test]
    fn null_clears_an_optional_field() {
        let changes = parse(r#"{"organisation": null, "website": null, "country": null}"#).unwrap();

        assert_eq!(changes.organisation, Change::Clear);
        assert_eq!(changes.website, Change::Clear);
        assert_eq!(changes.country, Change::Clear);
    }

    #[test]
    fn null_on_a_required_field_is_refused() {
        for field in [
            "display_name",
            "legal_name",
            "description",
            "postal_address",
        ] {
            let error = parse(&format!(r#"{{"{field}": null}}"#)).unwrap_err();
            assert_eq!(error.to_string(), format!("{field} cannot be cleared"));
        }
    }

    #[test]
    fn a_malformed_value_is_refused_with_its_reason() {
        let error = parse(r#"{"website": "ftp://example.com"}"#).unwrap_err();
        assert_eq!(
            error.to_string(),
            "website must be an absolute http or https URL"
        );
    }
}
