<?xml version="1.0" encoding="UTF-8"?>
<SCL xmlns="http://www.iec.ch/61850/2003/SCL" version="2007" revision="B">
  <Header id="ExampleSubstation" version="1" revision="1" toolID="iec61850-go" nameStructure="IEDName"/>
  <Communication>
    <SubNetwork name="ProcessBus" type="8-MMS">
      <ConnectedAP iedName="IED1" apName="AP1">
        <Address>
          <P type="IP">192.168.1.10</P>
          <P type="IP-SUBNET">255.255.255.0</P>
        </Address>
        <GSE ldInst="SENSORS" cbName="gcb01">
          <Address>
            <P type="MAC-Address">01-0C-CD-01-00-01</P>
            <P type="APPID">0x0001</P>
            <P type="VLAN-ID">0x001</P>
            <P type="VLAN-PRIORITY">4</P>
          </Address>
          <MinTime unit="s" multiplier="m">4</MinTime>
          <MaxTime unit="s" multiplier="m">1000</MaxTime>
        </GSE>
        <SMV ldInst="SENSORS" cbName="msvcb01">
          <Address>
            <P type="MAC-Address">01-0C-CD-04-00-01</P>
            <P type="APPID">0x4001</P>
            <P type="VLAN-ID">0x002</P>
            <P type="VLAN-PRIORITY">4</P>
          </Address>
        </SMV>
      </ConnectedAP>
    </SubNetwork>
  </Communication>
  <IED name="IED1" manufacturer="ExampleCorp" configVersion="1.0">
    <AccessPoint name="AP1">
      <Server>
        <LDevice inst="SENSORS">
          <LN0 lnClass="LLN0" inst="" lnType="LLN0_0">
            <DataSet name="AnalogValues">
              <FCDA ldInst="SENSORS" lnClass="MMXU" lnInst="1" doName="A" daName="cVal.mag.f" fc="MX"/>
              <FCDA ldInst="SENSORS" lnClass="MMXU" lnInst="1" doName="PhV" daName="cVal.mag.f" fc="MX"/>
            </DataSet>
            <GSEControl name="gcb01" datSet="AnalogValues" appID="IED1/LLN0.gcb01" confRev="1" type="GOOSE"/>
            <SampledValueControl name="msvcb01" datSet="AnalogValues" smvID="IED1_SV" confRev="1" smpRate="80" nofASDU="1"/>
          </LN0>
          <LN prefix="" lnClass="MMXU" inst="1" lnType="MMXU_0">
            <DOI name="A">
              <SDI name="cVal">
                <SDI name="mag">
                  <DAI name="f"><Val>0.0</Val></DAI>
                </SDI>
              </SDI>
            </DOI>
            <DOI name="PhV">
              <SDI name="cVal">
                <SDI name="mag">
                  <DAI name="f"><Val>230.0</Val></DAI>
                </SDI>
              </SDI>
            </DOI>
          </LN>
          <LN prefix="" lnClass="XCBR" inst="1" lnType="XCBR_0">
            <DOI name="Pos">
              <DAI name="stVal"><Val>2</Val></DAI>
            </DOI>
          </LN>
        </LDevice>
      </Server>
    </AccessPoint>
  </IED>
  <DataTypeTemplates>
    <LNodeType id="MMXU_0" lnClass="MMXU">
      <DO name="A" type="CMV_0"/>
      <DO name="PhV" type="CMV_0"/>
    </LNodeType>
    <LNodeType id="XCBR_0" lnClass="XCBR">
      <DO name="Pos" type="DPC_0"/>
    </LNodeType>
    <LNodeType id="LLN0_0" lnClass="LLN0"/>
    <DOType id="CMV_0" cdc="CMV">
      <DA name="cVal" fc="MX" bType="Struct" type="Vector_0"/>
      <DA name="q" fc="MX" bType="Quality"/>
      <DA name="t" fc="MX" bType="Timestamp"/>
    </DOType>
    <DOType id="DPC_0" cdc="DPC">
      <DA name="stVal" fc="ST" bType="Dbpos"/>
      <DA name="q" fc="ST" bType="Quality"/>
      <DA name="t" fc="ST" bType="Timestamp"/>
    </DOType>
  </DataTypeTemplates>
</SCL>
