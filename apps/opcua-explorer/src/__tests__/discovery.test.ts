import { describe, expect, it } from "vitest";
import { hostOf, renamedNote, type EndpointUrls as OpcEndpoint } from "../discovery";

const endpoint = (url: string, advertised_url?: string): OpcEndpoint & Record<string, unknown> => ({
  url,
  advertised_url,
  security_policy_uri: "http://opcfoundation.org/UA/SecurityPolicy#None",
  security_mode: "None",
  transport_profile_uri: "",
  security_level: 0,
  user_token_policies: ["Anonymous"],
});

describe("discovery host names", () => {
  it("reads the host of opc.tcp URLs", () => {
    expect(hostOf("opc.tcp://WIN11-VM:53530/OPCUA/SimulationServer")).toBe("win11-vm");
    expect(hostOf("opc.tcp://10.211.55.3")).toBe("10.211.55.3");
    expect(hostOf("opc.tcp://[fe80::1]:4840/x")).toBe("[fe80::1]");
    expect(hostOf("http://x")).toBe("");
  });

  it("says when the server advertises its own computer name", () => {
    const note = renamedNote([
      endpoint("opc.tcp://10.211.55.3:53530/OPCUA/SimulationServer", "opc.tcp://WIN11-VM:53530/OPCUA/SimulationServer"),
    ]);
    expect(note).toContain("win11-vm");
    expect(note).toContain("10.211.55.3");
  });

  it("says nothing when the names agree or the server sent none", () => {
    expect(renamedNote([endpoint("opc.tcp://plc:4840", "opc.tcp://PLC:4840")])).toBeNull();
    expect(renamedNote([endpoint("opc.tcp://plc:4840")])).toBeNull();
  });
});
