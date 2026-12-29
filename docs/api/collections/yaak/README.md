# Yaak API collection

Ready-made requests for [Yaak](https://yaak.app). Open this directory as a workspace there. The
passwords and tokens saved in it are encrypted, so enter your own. The variables the requests use are
not in it either, so define them in Yaak:

| Variable | Value for a local server |
|---|---|
| `BASE_URL` | `http://127.0.0.1:8900` |
| `AUTH_BASE_URL` | `http://127.0.0.1:8900/api/v1/auth` |
| `ADMIN_BASE_URL` | `http://127.0.0.1:8900/api/v1/admin` |
| `NEWSLETTER_API_BASE_URL` | `http://127.0.0.1:8900/api/v1/newsletters`; under `/api/v1/admin/newsletters` for the "Newsletters Admin" folder |
| `ACCESS_TOKEN` | The `access_token` a login answers |
| `NEWSLETTER_ID`, `PUBLISHER_ID`, `SUBSCRIPTION_ID` | Ids from earlier answers |

The [API reference](../../README.md) is the authority. The collection has no requests yet for Issues,
for one-click Unsubscribe or for the Profile's `postal_address`.
