"""Offline: Calendar tools — times, bodies, scope guards. No Google call is made.

  uv run python -m unittest discover -s tests -v
"""
import asyncio
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from gws_mcp import auth, server

CAL = "c_room@group.calendar.google.com"


class Times(unittest.TestCase):
    def test_a_date_is_an_all_day_value(self):
        self.assertEqual(server._when("2026-12-01", None), {"date": "2026-12-01"})

    def test_a_naive_time_carries_the_zone_name(self):
        self.assertEqual(server._when("2026-12-01T15:00", None),
                         {"dateTime": "2026-12-01T15:00:00", "timeZone": "America/Bogota"})
        self.assertEqual(server._when("2026-12-01T15:00", "Europe/Madrid")["timeZone"], "Europe/Madrid")

    def test_list_bounds_get_the_zone_offset(self):
        self.assertEqual(server._bound("2026-12-01", None), "2026-12-01T00:00:00-05:00")
        self.assertEqual(server._bound("2026-12-01T09:30", "America/Bogota"), "2026-12-01T09:30:00-05:00")
        self.assertEqual(server._bound("2026-12-01T09:30:00+00:00", None), "2026-12-01T09:30:00+00:00")

    def test_an_unknown_zone_is_an_error(self):
        out = server.calendar_events(time_zone="Mars/Olympus")
        self.assertIn("Mars/Olympus", out)


class Bodies(unittest.TestCase):
    def setUp(self):
        self.cal = mock.MagicMock()
        self.cal.events().insert().execute.return_value = {"id": "e1", "hangoutLink": "https://meet.google.com/x"}
        self.cal.events().patch().execute.return_value = {"id": "e1"}
        p = mock.patch.object(server, "_calendar_write", lambda: self.cal)
        p.start()
        self.addCleanup(p.stop)

    def test_create_sends_no_invitations_by_default_and_asks_for_meet(self):
        out = json.loads(server.calendar_event_create("Reunión", "2026-12-01T15:00", "2026-12-01T16:00", calendar_id=CAL,
                                                      location="Bogotá", attendees=["a@example.org"], meet=True))
        kw = self.cal.events().insert.call_args.kwargs
        self.assertEqual(out["meet"], "https://meet.google.com/x")
        self.assertEqual((kw["calendarId"], kw["sendUpdates"], kw["conferenceDataVersion"]), (CAL, "none", 1))
        body = kw["body"]
        self.assertEqual(body["summary"], "Reunión")
        self.assertEqual(body["start"], {"dateTime": "2026-12-01T15:00:00", "timeZone": "America/Bogota"})
        self.assertEqual(body["attendees"], [{"email": "a@example.org"}])
        self.assertEqual(body["conferenceData"]["createRequest"]["conferenceSolutionKey"], {"type": "hangoutsMeet"})

    def test_update_patches_only_the_given_fields(self):
        server.calendar_event_update("e1", calendar_id=CAL, location="Medellín")
        self.assertEqual(self.cal.events().patch.call_args.kwargs["body"], {"location": "Medellín"})

    def test_update_with_nothing_is_refused(self):
        self.assertIn("nothing to change", server.calendar_event_update("e1", calendar_id=CAL))

    def test_bad_send_updates_is_refused(self):
        out = server.calendar_event_create("x", "2026-12-01", "2026-12-02", send_updates="everyone")
        self.assertIn("send_updates must be one of", out)


class Guards(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        self.token = Path(self.dir.name, "t.json")

    def as_ident(self, *short):
        self.token.write_text(json.dumps({"scopes": auth.scope_list(list(short))}))
        ident = auth.Identity("t", Path("s.json"), self.token, ())
        return mock.patch.object(auth, "resolve", lambda a: ident)

    def test_read_only_calendar_cannot_create(self):
        with self.as_ident("calendar.readonly"), mock.patch.object(server, "_svc") as svc:
            out = server.calendar_event_create("x", "2026-12-01", "2026-12-02", account="t")
        self.assertIn("calendar.events", out)
        svc.assert_not_called()

    def test_events_scope_cannot_list_calendars(self):
        with self.as_ident("calendar.events"), mock.patch.object(server, "_svc") as svc:
            out = server.calendar_list(account="t")
        self.assertIn("calendar.calendarlist.readonly", out)
        svc.assert_not_called()

    def test_tools_are_registered_with_account(self):
        tools = {t.name: t for t in asyncio.run(server.mcp.list_tools())}
        for name in ("calendar_list", "calendar_events", "calendar_event_get", "calendar_event_create",
                     "calendar_event_update", "calendar_event_delete"):
            self.assertIn("account", tools[name].inputSchema["properties"], name)


if __name__ == "__main__":
    unittest.main()
