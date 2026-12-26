"""Asks to share a screen or a window as an app does, and says what came of it.

nix/pair-test.nix runs it. The last line is `shared ...`, `refused ...` or
`failed ...`.
"""
import asyncio

from dbus_fast import Message, MessageType, Variant
from dbus_fast.aio import MessageBus

PORTAL = "org.freedesktop.portal.Desktop"
PATH = "/org/freedesktop/portal/desktop"
SCREENCAST = "org.freedesktop.portal.ScreenCast"


async def main():
    bus = await MessageBus().connect()
    answers = asyncio.Queue()

    def heard(message):
        if message.message_type is MessageType.SIGNAL and message.member == "Response":
            answers.put_nowait(message.body)

    bus.add_message_handler(heard)
    await bus.call(
        Message(
            destination="org.freedesktop.DBus",
            path="/org/freedesktop/DBus",
            interface="org.freedesktop.DBus",
            member="AddMatch",
            signature="s",
            body=["type='signal',interface='org.freedesktop.portal.Request',member='Response'"],
        )
    )

    async def ask(member, signature, *body):
        reply = await bus.call(
            Message(
                destination=PORTAL,
                path=PATH,
                interface=SCREENCAST,
                member=member,
                signature=signature,
                body=list(body),
            )
        )
        if reply.message_type is MessageType.ERROR:
            raise RuntimeError(f"{member}: {reply.error_name} {reply.body}")
        code, results = await asyncio.wait_for(answers.get(), 120)
        print(f"{member}: {code} {results}", flush=True)
        return code, results

    token = Variant("s", "trial")
    options = {"session_handle_token": token, "handle_token": Variant("s", "one")}
    _, results = await ask("CreateSession", "a{sv}", options)
    session = results["session_handle"].value
    # Screens and windows.
    options = {"types": Variant("u", 3), "handle_token": Variant("s", "two")}
    await ask("SelectSources", "oa{sv}", session, options)
    options = {"handle_token": Variant("s", "three")}
    code, results = await ask("Start", "osa{sv}", session, "", options)
    if code == 0 and results["streams"].value:
        print(f"shared {results['streams'].value}", flush=True)
        # A share lasts as long as the app does.
        await asyncio.sleep(10)
    else:
        print(f"refused {code}", flush=True)


try:
    asyncio.run(main())
except Exception as error:
    print(f"failed {error!r}", flush=True)
