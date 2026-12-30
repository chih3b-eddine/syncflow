# Security

Report a problem privately: on GitHub, **Security → Report a vulnerability**.

## What is protected

- **Traffic** between devices uses TLS 1.3. Each device has its own certificate,
  and paired devices accept only the one they saw at pairing.
- **Pairing** proves that both sides know the code without sending it (SPAKE2,
  tied to the certificate). A code works once, for 10 minutes, and stops after
  five wrong tries.
- **Paired devices** can read, change and delete everything in the
  folders of the rules you accepted with them, and nothing outside. Remove a lost device on every device it was paired with.

## What is not

- Files are not encrypted where they are stored, on the SSD included.
- Tokens and the device's private key are files only your user account can read;
  they are not in the Keychain or the Android Keystore. Android never backs them up
  or moves them to a new phone.
- Releases have checksums but no signature of their own, and the Mac app is not
  signed by Apple. The Android app is signed.
