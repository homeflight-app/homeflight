# Reporting a security fault

Please report it in private, with **Report a vulnerability** in this repository's
[Security tab](https://github.com/homeflight-app/homeflight/security/advisories/new), or by e-mail to toxolabs@protonmail.com with
"security" in the subject, and not in a public issue. Say what you did, what happened and which version
you have. A test file or a few lines of code help more than a long text.

You will be answered the same way, told when a fix is out, and named in its notes if you want to be. There is no reward.

## Versions

Only the latest release gets fixes. The protocol is version 1 (`spec/wire.md`).

## What counts

`spec/threat-model.md` says what Homeflight protects and what it does not. Something that breaks one of its rows is a fault;
so is a row that promises more than the code does. Please try things on a relay of your own (`README.md` says how), not on
other people's.
