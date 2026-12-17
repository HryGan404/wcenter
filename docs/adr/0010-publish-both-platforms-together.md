# Publish Ubuntu and Windows packages together

Supersedes [ADR-0008](0008-verify-windows-before-supported-release.md)
and the physical release requirements in
[ADR-0005](0005-use-shared-core-with-native-platform-adapters.md),
[ADR-0006](0006-ship-native-windows-artifacts-with-user-scoped-state.md)
and [ADR-0007](0007-use-one-console-aware-windows-executable.md).

A single tag publishes Ubuntu 22.04 x86_64 and Windows 11 x64 as Supported
platforms. Require both native builds, package lifecycle tests and verification
of the uploaded files before publishing. A failure on either platform delays
the whole release. This keeps downloads for the same version together and
avoids losing a Windows candidate when a temporary artifact expires.

Desktop regression checks remain useful for shell integration, hotkeys and
mixed-DPI displays. Hosted tests have limited coverage of these interactions.
Neither platform requires a physical acceptance record or a second promotion
workflow. Retain the release environment approval and unsigned Windows warning.
