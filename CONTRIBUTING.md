# Contributing to regnmed

Thank you for considering a contribution!

## Contributor License Agreement (CLA)

regnmed is licensed under the AGPL-3.0, and the maintainer keeps the ability to license it on other terms as well (see [COMMERCIAL-LICENSE.md](COMMERCIAL-LICENSE.md)). To keep that possible, **all contributors must agree to the Contributor License Agreement** before their contribution can be merged. See [CLA.md](CLA.md).

In short, the CLA means:

- You keep the copyright to your contribution.
- You grant the project maintainer a broad license to use, modify, and **re-license** your contribution — including under commercial licenses.
- You confirm that the contribution is your own work and that you have the right to submit it.

By opening a pull request, you confirm that you have read and agree to the CLA. Please add the following line to your first pull request description:

> I have read the CLA and agree to its terms.

## Contributor benefits — negotiated per contribution

The CLA's license grant is strict and identical for all contributors — it is not negotiable. What **is** negotiated in each individual case, depending on the scope and value of your contribution, are the terms of your own subscription to the hosted service at regnmed.no: **price** (including free), **plan**, and **duration**. Reach out to the maintainer before or after contributing to discuss terms. See section 6 of the [CLA](CLA.md).

To be clear about what that is and isn't: regnmed is AGPL-3.0, so you may already run, modify and self-host it free of charge without asking anyone. The benefit on offer is on the hosted service — the thing we actually charge for.

## How to contribute

1. Fork the repository and create a feature branch.
2. Make your changes with clear, focused commits. Enable the repository's
   hooks once per checkout with `git config core.hooksPath .githooks`: the
   pre-push hook regenerates the API reference
   (`site/docs/scripts/gen-api-reference.py`) and refuses the push if it
   was stale, which CI would otherwise reject.
3. Open a pull request describing what you changed and why.
4. Include the CLA agreement line (see above) in your first PR.
