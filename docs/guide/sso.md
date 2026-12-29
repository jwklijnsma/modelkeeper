# Single sign-on

People can sign in with an account they have already, at any OpenID Connect provider: authentik,
Keycloak and the like. Signing in with a password stays possible, so you can always get in when the
provider is down.

## 1. At the provider

Make a confidential client (authentik: *OAuth2/OpenID provider* and an application) with

- redirect URI `https://modelkeeper.example.net/auth/callback`, on the address in `APP_URL`;
- the scopes `openid`, `profile` and `email`;
- a `groups` claim, if you want groups to decide who may do what. authentik has it by default. In
  Keycloak, add a *Group Membership* mapper named `groups` to the client.

## 2. In modelkeeper

| Variable | What |
|---|---|
| `MK_OIDC_ISSUER` | For authentik: `https://auth.example.net/application/o/modelkeeper/`. For Keycloak: `https://auth.example.net/realms/<realm>` |
| `MK_OIDC_CLIENT_ID`, `MK_OIDC_CLIENT_SECRET` | Of the client you made |
| `MK_OIDC_NAME` | The name on the button |
| `MK_OIDC_ALLOWED_GROUPS` | Groups that may sign in, comma separated. Empty: everybody the provider lets through |
| `MK_OIDC_OPERATOR_GROUPS` | Groups that become operator |
| `MK_OIDC_ADMIN_GROUPS` | Groups that become administrator |
| `MK_OIDC_LINK_BY_EMAIL` | See [below](#people-who-have-an-account-already). Default `false` |

It is on as soon as the first three are set. In the Helm chart the same settings are under `sso`.

## Who gets which role

- **With an operator or administrator group set**, the groups decide at every sign-in. Somebody in
  none of them, but allowed in, is a viewer. A role you change in the GUI lasts until the next
  sign-in.
- **Without those groups**, new people start as viewer and you change their role under **Users**.

The last administrator keeps that role, whatever the groups say.

## People who have an account already

A sign-in is linked to an existing account with the same e-mail address, if the provider says that
it verified the address. After that the account goes by the user's id at the provider, so a changed
address is no problem.

Some providers do not say so; authentik calls every address unverified since version 2025.10. Then
the sign-in is refused, because somebody could enter the address of your administrator in their own
profile. Set `MK_OIDC_LINK_BY_EMAIL=true` to link anyway, **only if** the people who can sign in
cannot change their address themselves, or are all administrators here.

## Two-factor authentication

Signing in at the provider does not ask for a code here, also with `MK_REQUIRE_2FA=true`: set that
up at the provider. Signing in with a password still does.
