# Users and roles

| Role | May |
|---|---|
| Viewer | See everything except users and the audit log |
| Operator | Also manage projects, clients, servers and models |
| Administrator | Also manage users and read the audit log |

Users are for the GUI only. What a *server* may do is set under
[Clients](projects.md#clients).

To let people sign in with an account they have already, see [Single sign-on](sso.md).

## Two-factor authentication

Everyone can turn it on under **Account and security** with an authenticator app. With
`MK_REQUIRE_2FA=true` (the default in the Helm chart) nobody gets further than that page until it
is on.

Someone who lost their phone uses a recovery code, or asks an administrator to reset two-factor
authentication for them under **Users**.

## Audit log

Sign-ins, failed sign-ins and every change, with who did it and when. Kept for a year. Transfers
are kept for three months.
