# Run the AI on your PC, not on the Pi

The PiCrawler can use an AI model that runs on another computer. The Pi sends
each message over the network and speaks the reply; no AI model is installed on
the Pi. This guide uses **Lemonade** (AMD's local AI server) on a **Windows** PC,
and **Tailscale** so the robot reaches the PC both at home and away.

How it fits together:

```
PiCrawler (Pi) ── Tailscale ──> Windows PC: Lemonade, port 13305
   microphone, speaker,          runs the model
   servos
```

Tailscale makes a private network between your own devices. At home it
connects them directly over your Wi-Fi, so it is as fast as a plain local
connection; away from home it still works, encrypted, without opening anything
to the internet. Use the PC's Tailscale name in the robot's settings and the
same setting works everywhere.

## On the Windows PC

1. **Install Lemonade** from <https://lemonade-server.ai> and open it once.

2. **Download a model.** In the Lemonade app, pick one from the model list, or
   in a terminal:

   ```powershell
   lemonade list
   lemonade pull Qwen3-4B-GGUF
   ```

   `lemonade list` shows the exact model names; you'll need that name for the
   robot's settings. A 3-8B "instruct" model is a good size for a talking robot.
   Models that reason before answering (marked "thinking") are smarter but take
   longer before the robot starts to speak.

3. **Let other devices connect.** Lemonade only accepts connections from the PC
   itself until you change this:

   ```powershell
   lemonade config set host=0.0.0.0
   ```

   Then restart Lemonade (quit it and start it again), so the change takes
   effect.

4. **Set an API key** (strongly recommended). With `host=0.0.0.0`, anyone who
   can reach the PC could otherwise use Lemonade, including its controls for
   shutting it down or changing settings. Make a random key (for example on the
   Pi: `python3 -c "import secrets; print(secrets.token_urlsafe(24))"`), then in
   **PowerShell run as administrator**:

   ```powershell
   [Environment]::SetEnvironmentVariable("LEMONADE_API_KEY", "paste-your-key-here", "Machine")
   ```

   Restart Lemonade again so it reads the key.

5. **Install Tailscale** from <https://tailscale.com/download> and sign in. Note
   the PC's name in the Tailscale app (for example `gaming-pc`).

6. **Open the firewall to your Tailscale devices only.** In PowerShell as
   administrator:

   ```powershell
   New-NetFirewallRule -DisplayName "Lemonade from Tailscale" -Direction Inbound -Protocol TCP -LocalPort 13305 -RemoteAddress 100.64.0.0/10 -Action Allow
   ```

   `100.64.0.0/10` is the address range Tailscale uses, so this lets in your own
   Tailscale devices and nothing else. If Windows asked earlier whether to allow
   Lemonade on networks and you clicked Allow, that broader rule still applies;
   the API key from step 4 protects it.

7. **Keep the PC awake.** The robot can't wake a sleeping PC. In Settings →
   System → Power, set sleep to "Never" while plugged in, at least while you use
   the robot.

## On the Pi

1. **Install Tailscale** and sign in with the same account:

   ```bash
   curl -fsSL https://tailscale.com/install.sh | sh
   sudo tailscale up
   ```

   Open the link it prints to sign in. Then check that the Pi can see the PC:

   ```bash
   tailscale ping gaming-pc
   ```

2. **Fill in the AI settings:**

   ```bash
   cd ~/picrawler/examples
   cp ai_settings_template.py ai_settings.py
   nano ai_settings.py
   ```

   Set these lines (with your PC's name, model name and key):

   ```python
   AI_PROVIDER = "openai_compatible"
   LOCAL_BASE_URL = "http://gaming-pc:13305/v1"
   LOCAL_MODEL = "Qwen3-4B-GGUF"
   LOCAL_API_KEY = "paste-your-key-here"
   ```

   If the short name doesn't work, use the full Tailscale name
   (`gaming-pc.your-tailnet.ts.net`) or the PC's `100.x.y.z` address from the
   Tailscale app.

3. **Test the connection, step by step:**

   ```bash
   sudo python3 23_ai_connection_test.py
   ```

   It checks that the name is found, the port answers, the key works, the model
   is there, and that the model replies. The first failed step says what to fix.
   The first reply can take a while: Lemonade loads the model on first use.

4. **Run the robot:**

   ```bash
   sudo python3 21_voice_active_crawler_ai.py
   ```

## If something fails

| What the test says | Usually means |
|---|---|
| Can't find a computer named ... | Tailscale is off on the Pi (`tailscale status`), or the name is misspelled |
| didn't answer within 5 seconds | The PC is off or asleep, Tailscale is off on the PC, or the firewall rule is missing |
| nothing accepts connections on port 13305 | Lemonade isn't running, or `host=0.0.0.0` wasn't set or Lemonade wasn't restarted |
| refused the API key | `LOCAL_API_KEY` doesn't match `LEMONADE_API_KEY` on the PC |
| doesn't list a model named ... | `LOCAL_MODEL` doesn't match a name from `lemonade list` |

If the PC can't be reached while the robot is running, the robot says "Sorry,
I can't reach my AI right now", prints the reason, and keeps listening, so it
picks up again once the PC is back. It never switches to Claude by itself.
