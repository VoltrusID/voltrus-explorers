import java.net.InetSocketAddress;
import java.util.Optional;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.function.Predicate;

import com.shimizukenta.secs.SecsCommunicator;
import com.shimizukenta.secs.SecsMessage;
import com.shimizukenta.secs.hsms.HsmsConnectionMode;
import com.shimizukenta.secs.hsmsss.HsmsSsCommunicator;
import com.shimizukenta.secs.hsmsss.HsmsSsCommunicatorConfig;
import com.shimizukenta.secs.secs2.Secs2;

/**
 * secs4java8 as the GEM host, against mt-secsgem's equipment simulator
 * (`cargo run -p mt-secsgem --example gem_sim -- 5020 127.0.0.1 --alarm-cycle`).
 *
 * <p>Prints one PASS or FAIL line per check; exits 1 when a check failed.</p>
 *
 * <pre>java -cp secs4java8.jar:. Host [port]</pre>
 */
public class Host {

	static final int SV_CONTROL_STATE = 2, SV_CHAMBER_PRESSURE = 10, SV_WAFER_COUNT = 12, SV_ACTIVE_PPID = 13;
	static final int EC_PROCESS_TIME = 1002, EC_MAX_WAFERS = 1004;
	static final int CE_STARTED = 100, CE_STOPPED = 102, ALARM_DOOR_OPEN = 2;

	static int pass = 0, fail = 0;
	static final BlockingQueue<SecsMessage> events = new LinkedBlockingQueue<>();
	static final BlockingQueue<SecsMessage> alarms = new LinkedBlockingQueue<>();
	static volatile boolean equipmentSentS1F13 = false;

	static void check(String id, boolean ok, Object detail) {
		if (ok) {
			pass++;
		} else {
			fail++;
		}
		System.out.println((ok ? "PASS " : "FAIL ") + id + " " + String.valueOf(detail).replaceAll("\\s+", " "));
	}

	static SecsCommunicator open(int port) throws Exception {
		HsmsSsCommunicatorConfig config = new HsmsSsCommunicatorConfig();
		config.socketAddress(new InetSocketAddress("127.0.0.1", port));
		config.connectionMode(HsmsConnectionMode.ACTIVE);
		config.sessionId(0);
		config.isEquip(false);
		config.linktest(2.0F);
		config.timeout().t3(10.0F);
		config.timeout().t5(1.0F);
		config.timeout().t6(5.0F);
		config.timeout().t8(5.0F);
		SecsCommunicator comm = HsmsSsCommunicator.newInstance(config);
		if (System.getenv("INTEROP_VERBOSE") != null) {
			comm.addSecsLogListener(log -> System.out.println("[s4j] " + log));
		}
		comm.addSecsMessageReceiveListener(msg -> {
			try {
				int s = msg.getStream(), f = msg.getFunction();
				if (s == 1 && f == 13) {
					equipmentSentS1F13 = true;
					comm.send(msg, 1, 14, false, Secs2.list(Secs2.binary((byte) 0), Secs2.list()));
				} else if (s == 6 && f == 11) {
					comm.send(msg, 6, 12, false, Secs2.binary((byte) 0));
					events.add(msg);
				} else if (s == 5 && f == 1) {
					comm.send(msg, 5, 2, false, Secs2.binary((byte) 0));
					alarms.add(msg);
				} else if (msg.wbit()) {
					comm.gem().s9f5(msg);
				}
			} catch (Exception e) {
				e.printStackTrace();
			}
		});
		comm.openAndWaitUntilCommunicatable(30, TimeUnit.SECONDS);
		return comm;
	}

	static Secs2 send(SecsCommunicator c, int s, int f, Secs2 body) throws Exception {
		Optional<SecsMessage> r = c.send(s, f, true, body);
		return r.get().secs2();
	}

	static int ack(Secs2 b) throws Exception {
		return b.getByte(0) & 0xff;
	}

	static long sv(SecsCommunicator c, int id) throws Exception {
		return send(c, 1, 3, Secs2.list(Secs2.uint4(id))).getLong(0, 0);
	}

	static SecsMessage await(BlockingQueue<SecsMessage> q, long seconds, Predicate<SecsMessage> p)
			throws InterruptedException {
		long end = System.nanoTime() + TimeUnit.SECONDS.toNanos(seconds);
		while (true) {
			long left = end - System.nanoTime();
			if (left <= 0) {
				return null;
			}
			SecsMessage m = q.poll(left, TimeUnit.NANOSECONDS);
			if (m == null) {
				return null;
			}
			try {
				if (p.test(m)) {
					return m;
				}
			} catch (RuntimeException ignore) {
			}
		}
	}

	static Secs2 command(SecsCommunicator c, String rcmd, Secs2 params) throws Exception {
		return send(c, 2, 41, Secs2.list(Secs2.ascii(rcmd), params));
	}

	static long ceid(SecsMessage m) {
		try {
			return m.secs2().getLong(1, 0);
		} catch (Exception e) {
			return -1;
		}
	}

	public static void main(String[] args) throws Exception {
		int port = args.length > 0 ? Integer.parseInt(args[0]) : 5020;
		SecsCommunicator c;
		try {
			c = open(port);
			check("hsms-select", true, "selected 127.0.0.1:" + port);
		} catch (Exception e) {
			check("hsms-select", false, e);
			finish();
			return;
		}
		try {
			run(c, port);
		} catch (Exception e) {
			check("unexpected-exception", false, e);
		}
		finish();
	}

	static void finish() {
		System.out.println("RESULT pass=" + pass + " fail=" + fail);
		System.exit(fail == 0 ? 0 : 1);
	}

	static void run(SecsCommunicator c, int port) throws Exception {
		Secs2 r = send(c, 1, 13, Secs2.list());
		check("S1F13", ack(r.get(0)) == 0 && !r.getAscii(1, 0).isEmpty(), r);
		Thread.sleep(500);
		check("S1F13-from-equipment", equipmentSentS1F13, "equipment sent S1F13 after select: " + equipmentSentS1F13);

		r = send(c, 1, 3, Secs2.list(Secs2.uint4(SV_CONTROL_STATE), Secs2.uint4(SV_WAFER_COUNT)));
		check("S1F3", r.size() == 2 && r.getLong(1, 0) >= 0, r);
		check("remote-control-state", r.getLong(0, 0) == 5, "ControlState SV = " + r.getLong(0, 0) + " (5 = online remote)");

		r = send(c, 1, 11, Secs2.list(Secs2.uint4(SV_CONTROL_STATE), Secs2.uint4(SV_CHAMBER_PRESSURE)));
		check("S1F11", r.size() == 2 && r.getAscii(0, 1).equals("ControlState")
				&& r.getAscii(1, 1).equals("ChamberPressure") && r.getAscii(1, 2).equals("mTorr"), r);

		r = send(c, 2, 13, Secs2.list(Secs2.uint4(EC_MAX_WAFERS)));
		check("S2F13", r.size() == 1 && r.getLong(0, 0) > 0, r);

		r = send(c, 2, 29, Secs2.list(Secs2.uint4(EC_MAX_WAFERS)));
		check("S2F29", r.getAscii(0, 1).equals("MaxWafersPerLot") && r.getLong(0, 2, 0) == 1
				&& r.getLong(0, 3, 0) == 25, r);

		r = send(c, 2, 15, Secs2.list(
				Secs2.list(Secs2.uint4(EC_MAX_WAFERS), Secs2.uint4(10)),
				Secs2.list(Secs2.uint4(EC_PROCESS_TIME), Secs2.uint4(600))));
		Secs2 back = send(c, 2, 13, Secs2.list(Secs2.uint4(EC_MAX_WAFERS)));
		check("S2F15-accept", ack(r) == 0 && back.getLong(0, 0) == 10, "EAC " + ack(r) + ", read back " + back);

		r = send(c, 2, 15, Secs2.list(Secs2.list(Secs2.uint4(EC_MAX_WAFERS), Secs2.uint4(99))));
		back = send(c, 2, 13, Secs2.list(Secs2.uint4(EC_MAX_WAFERS)));
		check("S2F15-out-of-range", ack(r) == 3 && back.getLong(0, 0) == 10, "EAC " + ack(r) + ", read back " + back);

		r = send(c, 2, 15, Secs2.list(Secs2.list(Secs2.uint4(9999), Secs2.uint4(1))));
		check("S2F15-unknown", ack(r) == 1, "EAC " + ack(r));

		r = send(c, 2, 33, Secs2.list(Secs2.uint4(1), Secs2.list(
				Secs2.list(Secs2.uint4(1), Secs2.list(Secs2.uint4(SV_WAFER_COUNT), Secs2.uint4(SV_ACTIVE_PPID))))));
		check("S2F33", ack(r) == 0, "DRACK " + ack(r));

		r = send(c, 2, 35, Secs2.list(Secs2.uint4(2), Secs2.list(
				Secs2.list(Secs2.uint4(CE_STARTED), Secs2.list(Secs2.uint4(1))),
				Secs2.list(Secs2.uint4(CE_STOPPED), Secs2.list(Secs2.uint4(1))))));
		check("S2F35", ack(r) == 0, "LRACK " + ack(r));

		r = send(c, 2, 37, Secs2.list(Secs2.bool(true), Secs2.list(Secs2.uint4(CE_STARTED), Secs2.uint4(CE_STOPPED))));
		check("S2F37", ack(r) == 0, "ERACK " + ack(r));

		r = send(c, 5, 3, Secs2.list(Secs2.binary((byte) 0x80), Secs2.uint4()));
		check("S5F3", ack(r) == 0, "ACKC5 " + ack(r));

		events.clear();
		r = command(c, "START", Secs2.list(Secs2.list(Secs2.ascii("PPID"), Secs2.ascii("ETCH_SIO2"))));
		check("S2F41-START", ack(r.get(0)) == 0, r);
		SecsMessage ev = await(events, 10, m -> ceid(m) == CE_STARTED);
		check("S6F11-started", ev != null && ev.secs2().get(2, 0, 1).getAscii(1).equals("ETCH_SIO2"),
				ev == null ? "no S6F11" : ev.secs2());

		r = command(c, "STOP", Secs2.list());
		check("S2F41-STOP", ack(r.get(0)) == 0, r);
		ev = await(events, 10, m -> ceid(m) == CE_STOPPED);
		check("S6F11-stopped", ev != null && ev.secs2().get(2).size() == 1, ev == null ? "no S6F11" : ev.secs2());

		r = command(c, "NOPE", Secs2.list());
		check("S2F41-unknown", ack(r.get(0)) == 1, r);

		SecsMessage al = await(alarms, 15, m -> true);
		check("S5F1", al != null && al.wbit(), al == null ? "no S5F1" : al.secs2());

		r = send(c, 5, 5, Secs2.uint4());
		check("S5F5", r.size() == 3, r);

		r = send(c, 1, 15, Secs2.empty());
		long state = sv(c, SV_CONTROL_STATE);
		Secs2 refused = command(c, "START", Secs2.list());
		check("S1F15-offline", ack(r) == 0 && state == 3 && ack(refused.get(0)) == 2,
				"OFLACK " + ack(r) + ", ControlState " + state + ", START while offline HCACK " + ack(refused.get(0)));

		r = send(c, 1, 17, Secs2.empty());
		state = sv(c, SV_CONTROL_STATE);
		check("S1F17-online", ack(r) == 0 && state == 5, "ONLACK " + ack(r) + ", ControlState " + state);

		// Link loss: drop this session and connect again, as a host does after a network fault.
		c.close();
		Thread.sleep(500);
		String last = "";
		boolean ok = false;
		int attempts = 0;
		long end = System.nanoTime() + TimeUnit.SECONDS.toNanos(40);
		while (!ok && System.nanoTime() < end) {
			attempts++;
			try {
				SecsCommunicator again = open(port);
				r = send(again, 1, 13, Secs2.list());
				long cs = sv(again, SV_CONTROL_STATE);
				ok = ack(r.get(0)) == 0;
				last = "S1F13 " + r + ", ControlState " + cs;
				again.close();
			} catch (Exception e) {
				last = e.toString();
			}
		}
		check("reconnect", ok, "after " + attempts + " attempt(s): " + last);
	}
}
