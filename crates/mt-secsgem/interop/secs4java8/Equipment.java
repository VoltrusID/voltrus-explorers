import java.net.InetSocketAddress;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

import com.shimizukenta.secs.SecsCommunicator;
import com.shimizukenta.secs.SecsMessage;
import com.shimizukenta.secs.hsms.HsmsConnectionMode;
import com.shimizukenta.secs.hsmsss.HsmsSsCommunicator;
import com.shimizukenta.secs.hsmsss.HsmsSsCommunicatorConfig;
import com.shimizukenta.secs.secs2.Secs2;
import com.shimizukenta.secs.secs2.Secs2Item;

/**
 * The interop equipment profile (interop/README.md) on secs4java8, passive HSMS-SS.
 *
 * <p>secs4java8 supplies HSMS-SS and the SECS-II codec; the few GEM answers below are written by
 * hand, because its GEM layer is mostly host-side helpers.</p>
 *
 * <pre>java -cp secs4java8.jar:. Equipment [port]</pre>
 */
public class Equipment {

	static final long SV_TEMPERATURE = 1101, SV_STATUS = 1102, EC_SETPOINT = 2001;
	static final long CE_STARTED = 3001, CE_STOPPED = 3002, ALARM = 4001;

	final int port;
	final ExecutorService worker = Executors.newSingleThreadExecutor();
	volatile SecsCommunicator comm;

	// Model, guarded by `this`.
	long setpoint = 50;
	String status = "IDLE";
	boolean alarmSet = false, alarmEnabled = false;
	final Map<Long, List<Long>> reports = new LinkedHashMap<>();
	final Map<Long, List<Long>> links = new HashMap<>();
	final List<Long> enabled = new ArrayList<>();
	long dataId = 1;

	Equipment(int port) {
		this.port = port;
	}

	public static void main(String[] args) throws Exception {
		int port = args.length > 0 ? Integer.parseInt(args[0]) : 5010;
		Equipment eq = new Equipment(port);
		eq.open();
		System.out.println("secs4java8 equipment listening on 127.0.0.1:" + port);
		synchronized (Equipment.class) {
			Equipment.class.wait();
		}
	}

	void open() throws Exception {
		HsmsSsCommunicatorConfig config = new HsmsSsCommunicatorConfig();
		config.socketAddress(new InetSocketAddress("127.0.0.1", port));
		config.connectionMode(HsmsConnectionMode.PASSIVE);
		config.sessionId(0);
		config.isEquip(true);
		config.notLinktest();
		config.timeout().t3(10.0F);
		config.timeout().t6(5.0F);
		config.timeout().t7(10.0F);
		config.timeout().t8(5.0F);
		config.gem().mdln("INTEROP");
		config.gem().softrev("1.0");
		SecsCommunicator c = HsmsSsCommunicator.newInstance(config);
		c.addSecsLogListener(log -> System.out.println("[s4j] " + log));
		c.addSecsMessageReceiveListener(msg -> {
			try {
				handle(c, msg);
			} catch (Exception e) {
				e.printStackTrace();
			}
		});
		c.open();
		comm = c;
	}

	/** Drops the link (no Separate) and listens again a second later. */
	void dropAndReopen() {
		worker.submit(() -> {
			try {
				Thread.sleep(300);
				comm.close();
				Thread.sleep(1000);
				open();
				System.out.println("secs4java8 equipment listening again");
			} catch (Exception e) {
				e.printStackTrace();
			}
		});
	}

	static long id(Secs2 s, int... idx) throws Exception {
		return s.getLong(idx);
	}

	static List<Long> ids(Secs2 list) throws Exception {
		List<Long> out = new ArrayList<>();
		for (int i = 0; i < list.size(); i++) {
			out.add(list.getLong(i, 0));
		}
		return out;
	}

	synchronized Secs2 sv(long id) {
		if (id == SV_TEMPERATURE) {
			return Secs2.uint4("RUNNING".equals(status) ? 80 : 25);
		}
		if (id == SV_STATUS) {
			return Secs2.ascii(status);
		}
		if (id == EC_SETPOINT) {
			return Secs2.uint4(setpoint);
		}
		return Secs2.list();
	}

	void handle(SecsCommunicator c, SecsMessage msg) throws Exception {
		int s = msg.getStream(), f = msg.getFunction();
		Secs2 body = msg.secs2();
		if (msg.sessionId() != 0) {
			c.gem().s9f1(msg);
			return;
		}
		switch (s * 1000 + f) {
		case 1001:
			c.send(msg, 1, 2, false, Secs2.list(Secs2.ascii("INTEROP"), Secs2.ascii("1.0")));
			return;
		case 1013:
			c.send(msg, 1, 14, false, Secs2.list(Secs2.binary((byte) 0),
					Secs2.list(Secs2.ascii("INTEROP"), Secs2.ascii("1.0"))));
			return;
		case 1003: {
			List<Long> want = body.size() == 0 ? List.of(SV_TEMPERATURE, SV_STATUS) : ids(body);
			List<Secs2> out = new ArrayList<>();
			for (long id : want) {
				out.add(id == EC_SETPOINT ? Secs2.list() : sv(id));
			}
			c.send(msg, 1, 4, false, Secs2.list(out));
			return;
		}
		case 1011: {
			List<Long> want = body.size() == 0 ? List.of(SV_TEMPERATURE, SV_STATUS) : ids(body);
			List<Secs2> out = new ArrayList<>();
			for (long id : want) {
				String name = id == SV_TEMPERATURE ? "Temperature" : id == SV_STATUS ? "Status" : "";
				String units = id == SV_TEMPERATURE ? "C" : "";
				out.add(Secs2.list(Secs2.uint4(id), Secs2.ascii(name), Secs2.ascii(units)));
			}
			c.send(msg, 1, 12, false, Secs2.list(out));
			return;
		}
		case 2013: {
			List<Long> want = body.size() == 0 ? List.of(EC_SETPOINT) : ids(body);
			List<Secs2> out = new ArrayList<>();
			for (long id : want) {
				out.add(id == EC_SETPOINT ? sv(id) : Secs2.list());
			}
			c.send(msg, 2, 14, false, Secs2.list(out));
			return;
		}
		case 2029: {
			List<Long> want = body.size() == 0 ? List.of(EC_SETPOINT) : ids(body);
			List<Secs2> out = new ArrayList<>();
			for (long id : want) {
				if (id == EC_SETPOINT) {
					out.add(Secs2.list(Secs2.uint4(id), Secs2.ascii("Setpoint"), Secs2.uint4(0),
							Secs2.uint4(100), Secs2.uint4(50), Secs2.ascii("C")));
				} else {
					out.add(Secs2.list(Secs2.uint4(id), Secs2.ascii(""), Secs2.ascii(""),
							Secs2.ascii(""), Secs2.ascii(""), Secs2.ascii("")));
				}
			}
			c.send(msg, 2, 30, false, Secs2.list(out));
			return;
		}
		case 2015: {
			byte eac = 0;
			Long value = null;
			for (int i = 0; i < body.size(); i++) {
				if (id(body, i, 0, 0) != EC_SETPOINT) {
					eac = 1;
					break;
				}
				long v = body.getLong(i, 1, 0);
				if (v < 0 || v > 100) {
					eac = 3;
					break;
				}
				value = v;
			}
			if (eac == 0 && value != null) {
				synchronized (this) {
					setpoint = value;
				}
			}
			c.send(msg, 2, 16, false, Secs2.binary(eac));
			return;
		}
		case 2033: {
			byte drack = 0;
			Secs2 list = body.get(1);
			synchronized (this) {
				if (list.size() == 0) {
					reports.clear();
					links.clear();
				}
				for (int i = 0; i < list.size() && drack == 0; i++) {
					long rptid = id(list, i, 0, 0);
					List<Long> vids = ids(list.get(i, 1));
					for (long v : vids) {
						if (v != SV_TEMPERATURE && v != SV_STATUS && v != EC_SETPOINT) {
							drack = 4;
						}
					}
					if (drack == 0 && !vids.isEmpty() && reports.containsKey(rptid)) {
						drack = 3;
					}
				}
				if (drack == 0) {
					for (int i = 0; i < list.size(); i++) {
						long rptid = id(list, i, 0, 0);
						List<Long> vids = ids(list.get(i, 1));
						if (vids.isEmpty()) {
							reports.remove(rptid);
						} else {
							reports.put(rptid, vids);
						}
					}
				}
			}
			c.send(msg, 2, 34, false, Secs2.binary(drack));
			return;
		}
		case 2035: {
			byte lrack = 0;
			Secs2 list = body.get(1);
			synchronized (this) {
				for (int i = 0; i < list.size() && lrack == 0; i++) {
					long ceid = id(list, i, 0, 0);
					if (ceid != CE_STARTED && ceid != CE_STOPPED) {
						lrack = 4;
					}
					for (long r : ids(list.get(i, 1))) {
						if (!reports.containsKey(r)) {
							lrack = 5;
						}
					}
				}
				if (lrack == 0) {
					for (int i = 0; i < list.size(); i++) {
						links.put(id(list, i, 0, 0), ids(list.get(i, 1)));
					}
				}
			}
			c.send(msg, 2, 36, false, Secs2.binary(lrack));
			return;
		}
		case 2037: {
			boolean on = body.getBoolean(0, 0);
			Secs2 list = body.get(1);
			byte erack = 0;
			synchronized (this) {
				List<Long> ce = list.size() == 0 ? List.of(CE_STARTED, CE_STOPPED) : ids(list);
				for (long id : ce) {
					if (id != CE_STARTED && id != CE_STOPPED) {
						erack = 1;
					}
				}
				if (erack == 0) {
					for (long id : ce) {
						enabled.remove(id);
						if (on) {
							enabled.add(id);
						}
					}
				}
			}
			c.send(msg, 2, 38, false, Secs2.binary(erack));
			return;
		}
		case 2041: {
			String rcmd = body.getAscii(0);
			byte hcack;
			switch (rcmd) {
			case "START":
				hcack = 0;
				synchronized (this) {
					status = "RUNNING";
					alarmSet = true;
				}
				c.send(msg, 2, 42, false, Secs2.list(Secs2.binary(hcack), Secs2.list()));
				worker.submit(() -> {
					fire(CE_STARTED);
					alarm(true);
				});
				return;
			case "STOP":
				hcack = 0;
				synchronized (this) {
					status = "IDLE";
					alarmSet = false;
				}
				c.send(msg, 2, 42, false, Secs2.list(Secs2.binary(hcack), Secs2.list()));
				worker.submit(() -> {
					fire(CE_STOPPED);
					alarm(false);
				});
				return;
			case "DROP":
				c.send(msg, 2, 42, false, Secs2.list(Secs2.binary((byte) 0), Secs2.list()));
				dropAndReopen();
				return;
			default:
				c.send(msg, 2, 42, false, Secs2.list(Secs2.binary((byte) 1), Secs2.list()));
				return;
			}
		}
		case 5003: {
			boolean on = (body.getByte(0, 0) & 0x80) != 0;
			Secs2 alid = body.get(1);
			byte ack = 0;
			if (alid.secs2Item() != Secs2Item.LIST && alid.size() > 0 && alid.getLong(0) != ALARM) {
				ack = 1;
			} else {
				synchronized (this) {
					alarmEnabled = on;
				}
			}
			c.send(msg, 5, 4, false, Secs2.binary(ack));
			return;
		}
		case 5005: {
			Secs2 alarm;
			synchronized (this) {
				alarm = Secs2.list(Secs2.binary((byte) ((alarmSet ? 0x80 : 0) | 2)), Secs2.uint4(ALARM),
						Secs2.ascii("Overheat"));
			}
			c.send(msg, 5, 6, false, Secs2.list(alarm));
			return;
		}
		default:
			if (msg.wbit()) {
				c.gem().s9f5(msg);
			}
		}
	}

	void fire(long ceid) {
		try {
			Secs2 body;
			synchronized (this) {
				if (!enabled.contains(ceid)) {
					return;
				}
				List<Secs2> rpts = new ArrayList<>();
				for (long r : links.getOrDefault(ceid, List.of())) {
					List<Secs2> values = new ArrayList<>();
					for (long v : reports.getOrDefault(r, List.of())) {
						values.add(sv(v));
					}
					rpts.add(Secs2.list(Secs2.uint4(r), Secs2.list(values)));
				}
				body = Secs2.list(Secs2.uint4(dataId++), Secs2.uint4(ceid), Secs2.list(rpts));
			}
			comm.send(6, 11, true, body);
		} catch (Exception e) {
			e.printStackTrace();
		}
	}

	void alarm(boolean set) {
		try {
			synchronized (this) {
				if (!alarmEnabled) {
					return;
				}
			}
			comm.send(5, 1, true, Secs2.list(Secs2.binary((byte) ((set ? 0x80 : 0) | 2)),
					Secs2.uint4(ALARM), Secs2.ascii("Overheat")));
		} catch (Exception e) {
			e.printStackTrace();
		}
	}
}
