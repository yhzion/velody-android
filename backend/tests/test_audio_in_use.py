"""The gateway's log names the microphone and the output the phone uses."""

import asyncio
import json
import unittest

import test_voice_gateway


class AudioInUseTest(unittest.TestCase):
    def test_the_log_names_the_microphone_and_the_output(self):
        async def script(ws):
            await ws.send(json.dumps({"type": "aecho", "aecho": False, "mic": "builtin_mic", "output": "bt_a2dp"}))
            await asyncio.sleep(0.1)
            await ws.send(json.dumps({"type": "aecho", "aecho": False}))  # the session ended: nothing to name
            await asyncio.sleep(0.1)

        with self.assertLogs("velody.gateway", "INFO") as logs:
            test_voice_gateway.LoopbackTest.run_gateway_with_holder(self, script, None, {})
        named = [line for line in logs.output if "microphone" in line]
        self.assertEqual(len(named), 1)
        self.assertIn("microphone builtin_mic, sound bt_a2dp, echo cancelled False", named[0])


if __name__ == "__main__":
    unittest.main()
