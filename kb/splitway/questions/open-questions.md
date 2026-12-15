---
title: "Open questions"
tags: [splitway, questions]
---

# Open questions

| # | Question | Where it stands |
|---|---|---|
| Q1 | A real drop gives two notices, lost and back, because the first retry comes at 5 s, as long as the grace before the notice. Wait longer before telling? | The spec fixes both numbers. The product owner has not changed them |
| Q2 | A VPN that stops answering is noticed after about 40 s. Check more often? | Three failed checks, one every 15 s. Not asked yet |
| Q3 | A VPN server given by name that resolves to the local network is not recognised, so all traffic is refused | Rare. Only addresses are read from the profile |
| Q4 | When does the extension go to extensions.gnome.org? | When its author can explain every file (`docs/publishing.md`) |

## Answered

| Question | Answer |
|---|---|
| What happens to destinations when their VPN is down? | They go out directly, with a notice. No kill switch |
| May anything ask for a password? | Never |
| What does GNOME's own switch mean for a managed VPN? | All traffic |
| Should destinations use Tailscale accounts? | No, after trying it (ADR-0007) |
