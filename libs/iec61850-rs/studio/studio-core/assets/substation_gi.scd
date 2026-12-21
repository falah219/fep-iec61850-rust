<?xml version="1.0" encoding="UTF-8"?>
<!-- Contoh SCD gardu induk 150/20 kV untuk HMI single line diagram IEC 61850 Studio.
     Satu RTU / gateway (RTU1) dengan satu logical device per bay: PMT (XCBR1/CSWI1),
     PMS bus (XSWI2/CSWI2), PMS line (XSWI3/CSWI3), PMS tanah (XSWI4/CSWI4), CT, VT, MMXU.
     Bagian Substation menggambarkan topologi untuk diagram. -->
<SCL xmlns="http://www.iec.ch/61850/2003/SCL" version="2007" revision="B">
  <Header id="GI_DEMO" version="1" revision="1" toolID="iec61850-studio" nameStructure="IEDName"/>
  <Substation name="GI_DEMO" desc="Gardu Induk Demo 150/20 kV">
    <VoltageLevel name="150kV" desc="Busbar 150 kV">
      <Voltage unit="V" multiplier="k">150</Voltage>
      <Bay name="BB1" desc="Busbar 150 kV"><ConnectivityNode name="CN_BB1" pathName="GI_DEMO/150kV/BB1/CN_BB1"/></Bay>
        <Bay name="PHT_A" desc="Penghantar A">
          <ConductingEquipment name="QB1" type="DIS" desc="PMS bus"><Terminal name="T1" connectivityNode="GI_DEMO/150kV/BB1/CN_BB1" cNodeName="CN_BB1"/><Terminal name="T2" connectivityNode="GI_DEMO/150kV/PHT_A/CN1" cNodeName="CN1"/><LNode iedName="RTU1" ldInst="L1" lnClass="CSWI" lnInst="2"/><LNode iedName="RTU1" ldInst="L1" lnClass="XSWI" lnInst="2"/></ConductingEquipment>
          <ConductingEquipment name="QA1" type="CBR" desc="PMT"><Terminal name="T1" connectivityNode="GI_DEMO/150kV/PHT_A/CN1" cNodeName="CN1"/><Terminal name="T2" connectivityNode="GI_DEMO/150kV/PHT_A/CN2" cNodeName="CN2"/><LNode iedName="RTU1" ldInst="L1" lnClass="CSWI" lnInst="1"/><LNode iedName="RTU1" ldInst="L1" lnClass="XCBR" lnInst="1"/></ConductingEquipment>
          <ConductingEquipment name="BI1" type="CTR" desc="CT"><Terminal name="T1" connectivityNode="GI_DEMO/150kV/PHT_A/CN2" cNodeName="CN2"/><Terminal name="T2" connectivityNode="GI_DEMO/150kV/PHT_A/CN3" cNodeName="CN3"/><LNode iedName="RTU1" ldInst="L1" lnClass="TCTR" lnInst="1"/></ConductingEquipment>
          <ConductingEquipment name="QB9" type="DIS" desc="PMS line"><Terminal name="T1" connectivityNode="GI_DEMO/150kV/PHT_A/CN3" cNodeName="CN3"/><Terminal name="T2" connectivityNode="GI_DEMO/150kV/PHT_A/CN4" cNodeName="CN4"/><LNode iedName="RTU1" ldInst="L1" lnClass="CSWI" lnInst="3"/><LNode iedName="RTU1" ldInst="L1" lnClass="XSWI" lnInst="3"/></ConductingEquipment>
          <ConductingEquipment name="QC9" type="DIS" desc="PMS tanah"><Terminal name="T1" connectivityNode="GI_DEMO/150kV/PHT_A/CN4" cNodeName="CN4"/><Terminal name="T2" connectivityNode="GI_DEMO/grounded" cNodeName="grounded"/><LNode iedName="RTU1" ldInst="L1" lnClass="CSWI" lnInst="4"/><LNode iedName="RTU1" ldInst="L1" lnClass="XSWI" lnInst="4"/></ConductingEquipment>
          <ConductingEquipment name="BU1" type="VTR" desc="VT"><Terminal name="T1" connectivityNode="GI_DEMO/150kV/PHT_A/CN4" cNodeName="CN4"/><LNode iedName="RTU1" ldInst="L1" lnClass="TVTR" lnInst="1"/></ConductingEquipment>
          <ConductingEquipment name="L" type="IFL" desc="Saluran"><Terminal name="T1" connectivityNode="GI_DEMO/150kV/PHT_A/CN4" cNodeName="CN4"/></ConductingEquipment>
          <ConnectivityNode name="CN1" pathName="GI_DEMO/150kV/PHT_A/CN1"/><ConnectivityNode name="CN2" pathName="GI_DEMO/150kV/PHT_A/CN2"/><ConnectivityNode name="CN3" pathName="GI_DEMO/150kV/PHT_A/CN3"/><ConnectivityNode name="CN4" pathName="GI_DEMO/150kV/PHT_A/CN4"/>
          <LNode iedName="RTU1" ldInst="L1" lnClass="MMXU" lnInst="1"/>
        </Bay>
        <Bay name="PHT_B" desc="Penghantar B">
          <ConductingEquipment name="QB1" type="DIS" desc="PMS bus"><Terminal name="T1" connectivityNode="GI_DEMO/150kV/BB1/CN_BB1" cNodeName="CN_BB1"/><Terminal name="T2" connectivityNode="GI_DEMO/150kV/PHT_B/CN1" cNodeName="CN1"/><LNode iedName="RTU1" ldInst="L2" lnClass="CSWI" lnInst="2"/><LNode iedName="RTU1" ldInst="L2" lnClass="XSWI" lnInst="2"/></ConductingEquipment>
          <ConductingEquipment name="QA1" type="CBR" desc="PMT"><Terminal name="T1" connectivityNode="GI_DEMO/150kV/PHT_B/CN1" cNodeName="CN1"/><Terminal name="T2" connectivityNode="GI_DEMO/150kV/PHT_B/CN2" cNodeName="CN2"/><LNode iedName="RTU1" ldInst="L2" lnClass="CSWI" lnInst="1"/><LNode iedName="RTU1" ldInst="L2" lnClass="XCBR" lnInst="1"/></ConductingEquipment>
          <ConductingEquipment name="BI1" type="CTR" desc="CT"><Terminal name="T1" connectivityNode="GI_DEMO/150kV/PHT_B/CN2" cNodeName="CN2"/><Terminal name="T2" connectivityNode="GI_DEMO/150kV/PHT_B/CN3" cNodeName="CN3"/><LNode iedName="RTU1" ldInst="L2" lnClass="TCTR" lnInst="1"/></ConductingEquipment>
          <ConductingEquipment name="QB9" type="DIS" desc="PMS line"><Terminal name="T1" connectivityNode="GI_DEMO/150kV/PHT_B/CN3" cNodeName="CN3"/><Terminal name="T2" connectivityNode="GI_DEMO/150kV/PHT_B/CN4" cNodeName="CN4"/><LNode iedName="RTU1" ldInst="L2" lnClass="CSWI" lnInst="3"/><LNode iedName="RTU1" ldInst="L2" lnClass="XSWI" lnInst="3"/></ConductingEquipment>
          <ConductingEquipment name="QC9" type="DIS" desc="PMS tanah"><Terminal name="T1" connectivityNode="GI_DEMO/150kV/PHT_B/CN4" cNodeName="CN4"/><Terminal name="T2" connectivityNode="GI_DEMO/grounded" cNodeName="grounded"/><LNode iedName="RTU1" ldInst="L2" lnClass="CSWI" lnInst="4"/><LNode iedName="RTU1" ldInst="L2" lnClass="XSWI" lnInst="4"/></ConductingEquipment>
          <ConductingEquipment name="BU1" type="VTR" desc="VT"><Terminal name="T1" connectivityNode="GI_DEMO/150kV/PHT_B/CN4" cNodeName="CN4"/><LNode iedName="RTU1" ldInst="L2" lnClass="TVTR" lnInst="1"/></ConductingEquipment>
          <ConductingEquipment name="L" type="IFL" desc="Saluran"><Terminal name="T1" connectivityNode="GI_DEMO/150kV/PHT_B/CN4" cNodeName="CN4"/></ConductingEquipment>
          <ConnectivityNode name="CN1" pathName="GI_DEMO/150kV/PHT_B/CN1"/><ConnectivityNode name="CN2" pathName="GI_DEMO/150kV/PHT_B/CN2"/><ConnectivityNode name="CN3" pathName="GI_DEMO/150kV/PHT_B/CN3"/><ConnectivityNode name="CN4" pathName="GI_DEMO/150kV/PHT_B/CN4"/>
          <LNode iedName="RTU1" ldInst="L2" lnClass="MMXU" lnInst="1"/>
        </Bay>
        <Bay name="TRF1_150" desc="Trafo 1 sisi 150 kV">
          <ConductingEquipment name="QB1" type="DIS" desc="PMS bus"><Terminal name="T1" connectivityNode="GI_DEMO/150kV/BB1/CN_BB1" cNodeName="CN_BB1"/><Terminal name="T2" connectivityNode="GI_DEMO/150kV/TRF1_150/CN1" cNodeName="CN1"/><LNode iedName="RTU1" ldInst="T1H" lnClass="CSWI" lnInst="2"/><LNode iedName="RTU1" ldInst="T1H" lnClass="XSWI" lnInst="2"/></ConductingEquipment>
          <ConductingEquipment name="QA1" type="CBR" desc="PMT"><Terminal name="T1" connectivityNode="GI_DEMO/150kV/TRF1_150/CN1" cNodeName="CN1"/><Terminal name="T2" connectivityNode="GI_DEMO/150kV/TRF1_150/CN2" cNodeName="CN2"/><LNode iedName="RTU1" ldInst="T1H" lnClass="CSWI" lnInst="1"/><LNode iedName="RTU1" ldInst="T1H" lnClass="XCBR" lnInst="1"/></ConductingEquipment>
          <ConductingEquipment name="BI1" type="CTR" desc="CT"><Terminal name="T1" connectivityNode="GI_DEMO/150kV/TRF1_150/CN2" cNodeName="CN2"/><Terminal name="T2" connectivityNode="GI_DEMO/150kV/TRF1_150/CN3" cNodeName="CN3"/><LNode iedName="RTU1" ldInst="T1H" lnClass="TCTR" lnInst="1"/></ConductingEquipment>
          <ConductingEquipment name="QB9" type="DIS" desc="PMS line"><Terminal name="T1" connectivityNode="GI_DEMO/150kV/TRF1_150/CN3" cNodeName="CN3"/><Terminal name="T2" connectivityNode="GI_DEMO/150kV/TRF1_150/CN4" cNodeName="CN4"/><LNode iedName="RTU1" ldInst="T1H" lnClass="CSWI" lnInst="3"/><LNode iedName="RTU1" ldInst="T1H" lnClass="XSWI" lnInst="3"/></ConductingEquipment>
          <ConductingEquipment name="QC9" type="DIS" desc="PMS tanah"><Terminal name="T1" connectivityNode="GI_DEMO/150kV/TRF1_150/CN4" cNodeName="CN4"/><Terminal name="T2" connectivityNode="GI_DEMO/grounded" cNodeName="grounded"/><LNode iedName="RTU1" ldInst="T1H" lnClass="CSWI" lnInst="4"/><LNode iedName="RTU1" ldInst="T1H" lnClass="XSWI" lnInst="4"/></ConductingEquipment>
          <ConductingEquipment name="BU1" type="VTR" desc="VT"><Terminal name="T1" connectivityNode="GI_DEMO/150kV/TRF1_150/CN4" cNodeName="CN4"/><LNode iedName="RTU1" ldInst="T1H" lnClass="TVTR" lnInst="1"/></ConductingEquipment>
          <ConnectivityNode name="CN1" pathName="GI_DEMO/150kV/TRF1_150/CN1"/><ConnectivityNode name="CN2" pathName="GI_DEMO/150kV/TRF1_150/CN2"/><ConnectivityNode name="CN3" pathName="GI_DEMO/150kV/TRF1_150/CN3"/><ConnectivityNode name="CN4" pathName="GI_DEMO/150kV/TRF1_150/CN4"/>
          <LNode iedName="RTU1" ldInst="T1H" lnClass="MMXU" lnInst="1"/>
        </Bay>
    </VoltageLevel>
    <VoltageLevel name="20kV" desc="Busbar 20 kV">
      <Voltage unit="V" multiplier="k">20</Voltage>
      <Bay name="BB1" desc="Busbar 20 kV"><ConnectivityNode name="CN_BB1" pathName="GI_DEMO/20kV/BB1/CN_BB1"/></Bay>
        <Bay name="INC1" desc="Incoming Trafo 1">
          <ConductingEquipment name="QB1" type="DIS" desc="PMS bus"><Terminal name="T1" connectivityNode="GI_DEMO/20kV/BB1/CN_BB1" cNodeName="CN_BB1"/><Terminal name="T2" connectivityNode="GI_DEMO/20kV/INC1/CN1" cNodeName="CN1"/><LNode iedName="RTU1" ldInst="T1L" lnClass="CSWI" lnInst="2"/><LNode iedName="RTU1" ldInst="T1L" lnClass="XSWI" lnInst="2"/></ConductingEquipment>
          <ConductingEquipment name="QA1" type="CBR" desc="PMT"><Terminal name="T1" connectivityNode="GI_DEMO/20kV/INC1/CN1" cNodeName="CN1"/><Terminal name="T2" connectivityNode="GI_DEMO/20kV/INC1/CN2" cNodeName="CN2"/><LNode iedName="RTU1" ldInst="T1L" lnClass="CSWI" lnInst="1"/><LNode iedName="RTU1" ldInst="T1L" lnClass="XCBR" lnInst="1"/></ConductingEquipment>
          <ConductingEquipment name="BI1" type="CTR" desc="CT"><Terminal name="T1" connectivityNode="GI_DEMO/20kV/INC1/CN2" cNodeName="CN2"/><Terminal name="T2" connectivityNode="GI_DEMO/20kV/INC1/CN3" cNodeName="CN3"/><LNode iedName="RTU1" ldInst="T1L" lnClass="TCTR" lnInst="1"/></ConductingEquipment>
          <ConductingEquipment name="QC9" type="DIS" desc="PMS tanah"><Terminal name="T1" connectivityNode="GI_DEMO/20kV/INC1/CN3" cNodeName="CN3"/><Terminal name="T2" connectivityNode="GI_DEMO/grounded" cNodeName="grounded"/><LNode iedName="RTU1" ldInst="T1L" lnClass="CSWI" lnInst="4"/><LNode iedName="RTU1" ldInst="T1L" lnClass="XSWI" lnInst="4"/></ConductingEquipment>
          <ConductingEquipment name="BU1" type="VTR" desc="VT"><Terminal name="T1" connectivityNode="GI_DEMO/20kV/INC1/CN3" cNodeName="CN3"/><LNode iedName="RTU1" ldInst="T1L" lnClass="TVTR" lnInst="1"/></ConductingEquipment>
          <ConnectivityNode name="CN1" pathName="GI_DEMO/20kV/INC1/CN1"/><ConnectivityNode name="CN2" pathName="GI_DEMO/20kV/INC1/CN2"/><ConnectivityNode name="CN3" pathName="GI_DEMO/20kV/INC1/CN3"/><ConnectivityNode name="CN4" pathName="GI_DEMO/20kV/INC1/CN4"/>
          <LNode iedName="RTU1" ldInst="T1L" lnClass="MMXU" lnInst="1"/>
        </Bay>
        <Bay name="FDR_1" desc="Penyulang 1">
          <ConductingEquipment name="QB1" type="DIS" desc="PMS bus"><Terminal name="T1" connectivityNode="GI_DEMO/20kV/BB1/CN_BB1" cNodeName="CN_BB1"/><Terminal name="T2" connectivityNode="GI_DEMO/20kV/FDR_1/CN1" cNodeName="CN1"/><LNode iedName="RTU1" ldInst="F1" lnClass="CSWI" lnInst="2"/><LNode iedName="RTU1" ldInst="F1" lnClass="XSWI" lnInst="2"/></ConductingEquipment>
          <ConductingEquipment name="QA1" type="CBR" desc="PMT"><Terminal name="T1" connectivityNode="GI_DEMO/20kV/FDR_1/CN1" cNodeName="CN1"/><Terminal name="T2" connectivityNode="GI_DEMO/20kV/FDR_1/CN2" cNodeName="CN2"/><LNode iedName="RTU1" ldInst="F1" lnClass="CSWI" lnInst="1"/><LNode iedName="RTU1" ldInst="F1" lnClass="XCBR" lnInst="1"/></ConductingEquipment>
          <ConductingEquipment name="BI1" type="CTR" desc="CT"><Terminal name="T1" connectivityNode="GI_DEMO/20kV/FDR_1/CN2" cNodeName="CN2"/><Terminal name="T2" connectivityNode="GI_DEMO/20kV/FDR_1/CN3" cNodeName="CN3"/><LNode iedName="RTU1" ldInst="F1" lnClass="TCTR" lnInst="1"/></ConductingEquipment>
          <ConductingEquipment name="QC9" type="DIS" desc="PMS tanah"><Terminal name="T1" connectivityNode="GI_DEMO/20kV/FDR_1/CN3" cNodeName="CN3"/><Terminal name="T2" connectivityNode="GI_DEMO/grounded" cNodeName="grounded"/><LNode iedName="RTU1" ldInst="F1" lnClass="CSWI" lnInst="4"/><LNode iedName="RTU1" ldInst="F1" lnClass="XSWI" lnInst="4"/></ConductingEquipment>
          <ConductingEquipment name="BU1" type="VTR" desc="VT"><Terminal name="T1" connectivityNode="GI_DEMO/20kV/FDR_1/CN3" cNodeName="CN3"/><LNode iedName="RTU1" ldInst="F1" lnClass="TVTR" lnInst="1"/></ConductingEquipment>
          <ConductingEquipment name="CBL" type="CAB" desc="Kabel penyulang"><Terminal name="T1" connectivityNode="GI_DEMO/20kV/FDR_1/CN3" cNodeName="CN3"/></ConductingEquipment>
          <ConnectivityNode name="CN1" pathName="GI_DEMO/20kV/FDR_1/CN1"/><ConnectivityNode name="CN2" pathName="GI_DEMO/20kV/FDR_1/CN2"/><ConnectivityNode name="CN3" pathName="GI_DEMO/20kV/FDR_1/CN3"/><ConnectivityNode name="CN4" pathName="GI_DEMO/20kV/FDR_1/CN4"/>
          <LNode iedName="RTU1" ldInst="F1" lnClass="MMXU" lnInst="1"/>
        </Bay>
        <Bay name="FDR_2" desc="Penyulang 2">
          <ConductingEquipment name="QB1" type="DIS" desc="PMS bus"><Terminal name="T1" connectivityNode="GI_DEMO/20kV/BB1/CN_BB1" cNodeName="CN_BB1"/><Terminal name="T2" connectivityNode="GI_DEMO/20kV/FDR_2/CN1" cNodeName="CN1"/><LNode iedName="RTU1" ldInst="F2" lnClass="CSWI" lnInst="2"/><LNode iedName="RTU1" ldInst="F2" lnClass="XSWI" lnInst="2"/></ConductingEquipment>
          <ConductingEquipment name="QA1" type="CBR" desc="PMT"><Terminal name="T1" connectivityNode="GI_DEMO/20kV/FDR_2/CN1" cNodeName="CN1"/><Terminal name="T2" connectivityNode="GI_DEMO/20kV/FDR_2/CN2" cNodeName="CN2"/><LNode iedName="RTU1" ldInst="F2" lnClass="CSWI" lnInst="1"/><LNode iedName="RTU1" ldInst="F2" lnClass="XCBR" lnInst="1"/></ConductingEquipment>
          <ConductingEquipment name="BI1" type="CTR" desc="CT"><Terminal name="T1" connectivityNode="GI_DEMO/20kV/FDR_2/CN2" cNodeName="CN2"/><Terminal name="T2" connectivityNode="GI_DEMO/20kV/FDR_2/CN3" cNodeName="CN3"/><LNode iedName="RTU1" ldInst="F2" lnClass="TCTR" lnInst="1"/></ConductingEquipment>
          <ConductingEquipment name="QC9" type="DIS" desc="PMS tanah"><Terminal name="T1" connectivityNode="GI_DEMO/20kV/FDR_2/CN3" cNodeName="CN3"/><Terminal name="T2" connectivityNode="GI_DEMO/grounded" cNodeName="grounded"/><LNode iedName="RTU1" ldInst="F2" lnClass="CSWI" lnInst="4"/><LNode iedName="RTU1" ldInst="F2" lnClass="XSWI" lnInst="4"/></ConductingEquipment>
          <ConductingEquipment name="BU1" type="VTR" desc="VT"><Terminal name="T1" connectivityNode="GI_DEMO/20kV/FDR_2/CN3" cNodeName="CN3"/><LNode iedName="RTU1" ldInst="F2" lnClass="TVTR" lnInst="1"/></ConductingEquipment>
          <ConductingEquipment name="CBL" type="CAB" desc="Kabel penyulang"><Terminal name="T1" connectivityNode="GI_DEMO/20kV/FDR_2/CN3" cNodeName="CN3"/></ConductingEquipment>
          <ConnectivityNode name="CN1" pathName="GI_DEMO/20kV/FDR_2/CN1"/><ConnectivityNode name="CN2" pathName="GI_DEMO/20kV/FDR_2/CN2"/><ConnectivityNode name="CN3" pathName="GI_DEMO/20kV/FDR_2/CN3"/><ConnectivityNode name="CN4" pathName="GI_DEMO/20kV/FDR_2/CN4"/>
          <LNode iedName="RTU1" ldInst="F2" lnClass="MMXU" lnInst="1"/>
        </Bay>
    </VoltageLevel>
    <PowerTransformer name="TR1" type="PTR" desc="Trafo 1 150/20 kV 60 MVA">
      <TransformerWinding name="W1" type="PTW"><Terminal name="T1" connectivityNode="GI_DEMO/150kV/TRF1_150/CN3" cNodeName="CN3" voltageLevelName="150kV" bayName="TRF1_150"/></TransformerWinding>
      <TransformerWinding name="W2" type="PTW"><Terminal name="T1" connectivityNode="GI_DEMO/20kV/INC1/CN3" cNodeName="CN3" voltageLevelName="20kV" bayName="INC1"/></TransformerWinding>
    </PowerTransformer>
  </Substation>
  <Communication>
    <SubNetwork name="StationBus" type="8-MMS">
      <ConnectedAP iedName="RTU1" apName="AP1">
        <Address>
          <P type="IP">127.0.0.1</P>
          <P type="IP-SUBNET">255.255.255.0</P>
        </Address>
      </ConnectedAP>
    </SubNetwork>
  </Communication>
  <IED name="RTU1" type="SubstationRTU" manufacturer="ExampleCorp" configVersion="2.0">
    <AccessPoint name="AP1">
      <Server>
        <LDevice inst="L1" desc="Penghantar A">
          <LN0 lnClass="LLN0" inst="" lnType="LLN0_T">
            <DataSet name="dsStatus"><FCDA ldInst="L1" lnClass="XCBR" lnInst="1" doName="Pos" fc="ST"/><FCDA ldInst="L1" lnClass="XSWI" lnInst="2" doName="Pos" fc="ST"/><FCDA ldInst="L1" lnClass="XSWI" lnInst="3" doName="Pos" fc="ST"/><FCDA ldInst="L1" lnClass="XSWI" lnInst="4" doName="Pos" fc="ST"/></DataSet>
            <DataSet name="dsMeas"><FCDA ldInst="L1" lnClass="MMXU" lnInst="1" doName="TotW" fc="MX"/><FCDA ldInst="L1" lnClass="MMXU" lnInst="1" doName="TotVAr" fc="MX"/><FCDA ldInst="L1" lnClass="MMXU" lnInst="1" doName="A" fc="MX"/></DataSet>
            <ReportControl name="brcbStatus" datSet="dsStatus" rptID="RTU1L1/LLN0$BR$brcbStatus" confRev="1" buffered="true" bufTime="50" intgPd="0">
              <TrgOps dchg="true" qchg="true" period="false" gi="true"/>
              <OptFields seqNum="true" timeStamp="true" dataSet="true" reasonCode="true" entryID="true" configRef="true"/>
              <RptEnabled max="2"/>
            </ReportControl>
            <ReportControl name="urcbMeas" datSet="dsMeas" rptID="RTU1L1/LLN0$RP$urcbMeas" confRev="1" buffered="false" bufTime="100" intgPd="5000">
              <TrgOps dchg="true" period="true" gi="true"/>
              <OptFields seqNum="true" timeStamp="true" dataSet="true" reasonCode="true" configRef="true"/>
              <RptEnabled max="2"/>
            </ReportControl>
            <DOI name="Mod"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI>
            <DOI name="Beh"><DAI name="stVal"><Val>on</Val></DAI></DOI>
            <DOI name="Health"><DAI name="stVal"><Val>Ok</Val></DAI></DOI>
            <DOI name="NamPlt"><DAI name="vendor"><Val>ExampleCorp</Val></DAI><DAI name="swRev"><Val>2.0.0</Val></DAI></DOI>
          </LN0>
          <LN lnClass="LPHD" inst="1" lnType="LPHD_T">
            <DOI name="PhyHealth"><DAI name="stVal"><Val>Ok</Val></DAI></DOI>
          </LN>
          <LN lnClass="XCBR" inst="1" lnType="XCBR_T" desc="QA1 PMT">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI>
          </LN>
          <LN lnClass="CSWI" inst="1" lnType="CSWI_T" desc="QA1 kontrol PMT">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>sbo-with-enhanced-security</Val></DAI><DAI name="sboTimeout"><Val>30000</Val></DAI></DOI>
          </LN>
          <LN lnClass="XSWI" inst="2" lnType="XSWI_T" desc="QB1">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI><DOI name="SwTyp"><DAI name="stVal"><Val>Disconnector</Val></DAI></DOI>
          </LN>
          <LN lnClass="CSWI" inst="2" lnType="CSWI_T" desc="QB1 kontrol">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>sbo-with-enhanced-security</Val></DAI><DAI name="sboTimeout"><Val>30000</Val></DAI></DOI>
          </LN>
          <LN lnClass="XSWI" inst="3" lnType="XSWI_T" desc="QB9">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI><DOI name="SwTyp"><DAI name="stVal"><Val>Disconnector</Val></DAI></DOI>
          </LN>
          <LN lnClass="CSWI" inst="3" lnType="CSWI_T" desc="QB9 kontrol">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>sbo-with-enhanced-security</Val></DAI><DAI name="sboTimeout"><Val>30000</Val></DAI></DOI>
          </LN>
          <LN lnClass="XSWI" inst="4" lnType="XSWI_T" desc="QC9">
            <DOI name="Pos"><DAI name="stVal"><Val>off</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI><DOI name="SwTyp"><DAI name="stVal"><Val>Earthing Switch</Val></DAI></DOI>
          </LN>
          <LN lnClass="CSWI" inst="4" lnType="CSWI_T" desc="QC9 kontrol">
            <DOI name="Pos"><DAI name="stVal"><Val>off</Val></DAI><DAI name="ctlModel"><Val>direct-with-enhanced-security</Val></DAI></DOI>
          </LN>
          <LN lnClass="TCTR" inst="1" lnType="TCTR_T"/>
          <LN lnClass="TVTR" inst="1" lnType="TVTR_T"/>
          <LN lnClass="MMXU" inst="1" lnType="MMXU_GI">
            <DOI name="TotW"><SDI name="mag"><DAI name="f"><Val>85.2</Val></DAI></SDI></DOI>
            <DOI name="TotVAr"><SDI name="mag"><DAI name="f"><Val>12.1</Val></DAI></SDI></DOI>
            <DOI name="Hz"><SDI name="mag"><DAI name="f"><Val>50.0</Val></DAI></SDI></DOI>
            <DOI name="PhV"><SDI name="phsA"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>87.0</Val></DAI></SDI></SDI></SDI><SDI name="phsB"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>87.0</Val></DAI></SDI></SDI></SDI><SDI name="phsC"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>87.0</Val></DAI></SDI></SDI></SDI></DOI>
            <DOI name="A"><SDI name="phsA"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>330</Val></DAI></SDI></SDI></SDI><SDI name="phsB"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>330</Val></DAI></SDI></SDI></SDI><SDI name="phsC"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>330</Val></DAI></SDI></SDI></SDI></DOI>
          </LN>
        </LDevice>
        <LDevice inst="L2" desc="Penghantar B">
          <LN0 lnClass="LLN0" inst="" lnType="LLN0_T">
            <DataSet name="dsStatus"><FCDA ldInst="L2" lnClass="XCBR" lnInst="1" doName="Pos" fc="ST"/><FCDA ldInst="L2" lnClass="XSWI" lnInst="2" doName="Pos" fc="ST"/><FCDA ldInst="L2" lnClass="XSWI" lnInst="3" doName="Pos" fc="ST"/><FCDA ldInst="L2" lnClass="XSWI" lnInst="4" doName="Pos" fc="ST"/></DataSet>
            <DataSet name="dsMeas"><FCDA ldInst="L2" lnClass="MMXU" lnInst="1" doName="TotW" fc="MX"/><FCDA ldInst="L2" lnClass="MMXU" lnInst="1" doName="TotVAr" fc="MX"/><FCDA ldInst="L2" lnClass="MMXU" lnInst="1" doName="A" fc="MX"/></DataSet>
            <ReportControl name="brcbStatus" datSet="dsStatus" rptID="RTU1L2/LLN0$BR$brcbStatus" confRev="1" buffered="true" bufTime="50" intgPd="0">
              <TrgOps dchg="true" qchg="true" period="false" gi="true"/>
              <OptFields seqNum="true" timeStamp="true" dataSet="true" reasonCode="true" entryID="true" configRef="true"/>
              <RptEnabled max="2"/>
            </ReportControl>
            <ReportControl name="urcbMeas" datSet="dsMeas" rptID="RTU1L2/LLN0$RP$urcbMeas" confRev="1" buffered="false" bufTime="100" intgPd="5000">
              <TrgOps dchg="true" period="true" gi="true"/>
              <OptFields seqNum="true" timeStamp="true" dataSet="true" reasonCode="true" configRef="true"/>
              <RptEnabled max="2"/>
            </ReportControl>
            <DOI name="Mod"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI>
            <DOI name="Beh"><DAI name="stVal"><Val>on</Val></DAI></DOI>
            <DOI name="Health"><DAI name="stVal"><Val>Ok</Val></DAI></DOI>
            <DOI name="NamPlt"><DAI name="vendor"><Val>ExampleCorp</Val></DAI><DAI name="swRev"><Val>2.0.0</Val></DAI></DOI>
          </LN0>
          <LN lnClass="LPHD" inst="1" lnType="LPHD_T">
            <DOI name="PhyHealth"><DAI name="stVal"><Val>Ok</Val></DAI></DOI>
          </LN>
          <LN lnClass="XCBR" inst="1" lnType="XCBR_T" desc="QA1 PMT">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI>
          </LN>
          <LN lnClass="CSWI" inst="1" lnType="CSWI_T" desc="QA1 kontrol PMT">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>sbo-with-enhanced-security</Val></DAI><DAI name="sboTimeout"><Val>30000</Val></DAI></DOI>
          </LN>
          <LN lnClass="XSWI" inst="2" lnType="XSWI_T" desc="QB1">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI><DOI name="SwTyp"><DAI name="stVal"><Val>Disconnector</Val></DAI></DOI>
          </LN>
          <LN lnClass="CSWI" inst="2" lnType="CSWI_T" desc="QB1 kontrol">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>sbo-with-enhanced-security</Val></DAI><DAI name="sboTimeout"><Val>30000</Val></DAI></DOI>
          </LN>
          <LN lnClass="XSWI" inst="3" lnType="XSWI_T" desc="QB9">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI><DOI name="SwTyp"><DAI name="stVal"><Val>Disconnector</Val></DAI></DOI>
          </LN>
          <LN lnClass="CSWI" inst="3" lnType="CSWI_T" desc="QB9 kontrol">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>sbo-with-enhanced-security</Val></DAI><DAI name="sboTimeout"><Val>30000</Val></DAI></DOI>
          </LN>
          <LN lnClass="XSWI" inst="4" lnType="XSWI_T" desc="QC9">
            <DOI name="Pos"><DAI name="stVal"><Val>off</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI><DOI name="SwTyp"><DAI name="stVal"><Val>Earthing Switch</Val></DAI></DOI>
          </LN>
          <LN lnClass="CSWI" inst="4" lnType="CSWI_T" desc="QC9 kontrol">
            <DOI name="Pos"><DAI name="stVal"><Val>off</Val></DAI><DAI name="ctlModel"><Val>direct-with-enhanced-security</Val></DAI></DOI>
          </LN>
          <LN lnClass="TCTR" inst="1" lnType="TCTR_T"/>
          <LN lnClass="TVTR" inst="1" lnType="TVTR_T"/>
          <LN lnClass="MMXU" inst="1" lnType="MMXU_GI">
            <DOI name="TotW"><SDI name="mag"><DAI name="f"><Val>62.4</Val></DAI></SDI></DOI>
            <DOI name="TotVAr"><SDI name="mag"><DAI name="f"><Val>9.8</Val></DAI></SDI></DOI>
            <DOI name="Hz"><SDI name="mag"><DAI name="f"><Val>50.0</Val></DAI></SDI></DOI>
            <DOI name="PhV"><SDI name="phsA"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>86.9</Val></DAI></SDI></SDI></SDI><SDI name="phsB"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>86.9</Val></DAI></SDI></SDI></SDI><SDI name="phsC"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>86.9</Val></DAI></SDI></SDI></SDI></DOI>
            <DOI name="A"><SDI name="phsA"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>245</Val></DAI></SDI></SDI></SDI><SDI name="phsB"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>245</Val></DAI></SDI></SDI></SDI><SDI name="phsC"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>245</Val></DAI></SDI></SDI></SDI></DOI>
          </LN>
        </LDevice>
        <LDevice inst="T1H" desc="Trafo 1 sisi 150 kV">
          <LN0 lnClass="LLN0" inst="" lnType="LLN0_T">
            <DataSet name="dsStatus"><FCDA ldInst="T1H" lnClass="XCBR" lnInst="1" doName="Pos" fc="ST"/><FCDA ldInst="T1H" lnClass="XSWI" lnInst="2" doName="Pos" fc="ST"/><FCDA ldInst="T1H" lnClass="XSWI" lnInst="3" doName="Pos" fc="ST"/><FCDA ldInst="T1H" lnClass="XSWI" lnInst="4" doName="Pos" fc="ST"/></DataSet>
            <DataSet name="dsMeas"><FCDA ldInst="T1H" lnClass="MMXU" lnInst="1" doName="TotW" fc="MX"/><FCDA ldInst="T1H" lnClass="MMXU" lnInst="1" doName="TotVAr" fc="MX"/><FCDA ldInst="T1H" lnClass="MMXU" lnInst="1" doName="A" fc="MX"/></DataSet>
            <ReportControl name="brcbStatus" datSet="dsStatus" rptID="RTU1T1H/LLN0$BR$brcbStatus" confRev="1" buffered="true" bufTime="50" intgPd="0">
              <TrgOps dchg="true" qchg="true" period="false" gi="true"/>
              <OptFields seqNum="true" timeStamp="true" dataSet="true" reasonCode="true" entryID="true" configRef="true"/>
              <RptEnabled max="2"/>
            </ReportControl>
            <ReportControl name="urcbMeas" datSet="dsMeas" rptID="RTU1T1H/LLN0$RP$urcbMeas" confRev="1" buffered="false" bufTime="100" intgPd="5000">
              <TrgOps dchg="true" period="true" gi="true"/>
              <OptFields seqNum="true" timeStamp="true" dataSet="true" reasonCode="true" configRef="true"/>
              <RptEnabled max="2"/>
            </ReportControl>
            <DOI name="Mod"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI>
            <DOI name="Beh"><DAI name="stVal"><Val>on</Val></DAI></DOI>
            <DOI name="Health"><DAI name="stVal"><Val>Ok</Val></DAI></DOI>
            <DOI name="NamPlt"><DAI name="vendor"><Val>ExampleCorp</Val></DAI><DAI name="swRev"><Val>2.0.0</Val></DAI></DOI>
          </LN0>
          <LN lnClass="LPHD" inst="1" lnType="LPHD_T">
            <DOI name="PhyHealth"><DAI name="stVal"><Val>Ok</Val></DAI></DOI>
          </LN>
          <LN lnClass="XCBR" inst="1" lnType="XCBR_T" desc="QA1 PMT">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI>
          </LN>
          <LN lnClass="CSWI" inst="1" lnType="CSWI_T" desc="QA1 kontrol PMT">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>sbo-with-enhanced-security</Val></DAI><DAI name="sboTimeout"><Val>30000</Val></DAI></DOI>
          </LN>
          <LN lnClass="XSWI" inst="2" lnType="XSWI_T" desc="QB1">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI><DOI name="SwTyp"><DAI name="stVal"><Val>Disconnector</Val></DAI></DOI>
          </LN>
          <LN lnClass="CSWI" inst="2" lnType="CSWI_T" desc="QB1 kontrol">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>sbo-with-enhanced-security</Val></DAI><DAI name="sboTimeout"><Val>30000</Val></DAI></DOI>
          </LN>
          <LN lnClass="XSWI" inst="3" lnType="XSWI_T" desc="QB9">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI><DOI name="SwTyp"><DAI name="stVal"><Val>Disconnector</Val></DAI></DOI>
          </LN>
          <LN lnClass="CSWI" inst="3" lnType="CSWI_T" desc="QB9 kontrol">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>sbo-with-enhanced-security</Val></DAI><DAI name="sboTimeout"><Val>30000</Val></DAI></DOI>
          </LN>
          <LN lnClass="XSWI" inst="4" lnType="XSWI_T" desc="QC9">
            <DOI name="Pos"><DAI name="stVal"><Val>off</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI><DOI name="SwTyp"><DAI name="stVal"><Val>Earthing Switch</Val></DAI></DOI>
          </LN>
          <LN lnClass="CSWI" inst="4" lnType="CSWI_T" desc="QC9 kontrol">
            <DOI name="Pos"><DAI name="stVal"><Val>off</Val></DAI><DAI name="ctlModel"><Val>direct-with-enhanced-security</Val></DAI></DOI>
          </LN>
          <LN lnClass="TCTR" inst="1" lnType="TCTR_T"/>
          <LN lnClass="TVTR" inst="1" lnType="TVTR_T"/>
          <LN lnClass="MMXU" inst="1" lnType="MMXU_GI">
            <DOI name="TotW"><SDI name="mag"><DAI name="f"><Val>46.0</Val></DAI></SDI></DOI>
            <DOI name="TotVAr"><SDI name="mag"><DAI name="f"><Val>15.2</Val></DAI></SDI></DOI>
            <DOI name="Hz"><SDI name="mag"><DAI name="f"><Val>50.0</Val></DAI></SDI></DOI>
            <DOI name="PhV"><SDI name="phsA"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>87.0</Val></DAI></SDI></SDI></SDI><SDI name="phsB"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>87.0</Val></DAI></SDI></SDI></SDI><SDI name="phsC"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>87.0</Val></DAI></SDI></SDI></SDI></DOI>
            <DOI name="A"><SDI name="phsA"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>186</Val></DAI></SDI></SDI></SDI><SDI name="phsB"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>186</Val></DAI></SDI></SDI></SDI><SDI name="phsC"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>186</Val></DAI></SDI></SDI></SDI></DOI>
          </LN>
        </LDevice>
        <LDevice inst="T1L" desc="Incoming Trafo 1">
          <LN0 lnClass="LLN0" inst="" lnType="LLN0_T">
            <DataSet name="dsStatus"><FCDA ldInst="T1L" lnClass="XCBR" lnInst="1" doName="Pos" fc="ST"/><FCDA ldInst="T1L" lnClass="XSWI" lnInst="2" doName="Pos" fc="ST"/><FCDA ldInst="T1L" lnClass="XSWI" lnInst="4" doName="Pos" fc="ST"/></DataSet>
            <DataSet name="dsMeas"><FCDA ldInst="T1L" lnClass="MMXU" lnInst="1" doName="TotW" fc="MX"/><FCDA ldInst="T1L" lnClass="MMXU" lnInst="1" doName="TotVAr" fc="MX"/><FCDA ldInst="T1L" lnClass="MMXU" lnInst="1" doName="A" fc="MX"/></DataSet>
            <ReportControl name="brcbStatus" datSet="dsStatus" rptID="RTU1T1L/LLN0$BR$brcbStatus" confRev="1" buffered="true" bufTime="50" intgPd="0">
              <TrgOps dchg="true" qchg="true" period="false" gi="true"/>
              <OptFields seqNum="true" timeStamp="true" dataSet="true" reasonCode="true" entryID="true" configRef="true"/>
              <RptEnabled max="2"/>
            </ReportControl>
            <ReportControl name="urcbMeas" datSet="dsMeas" rptID="RTU1T1L/LLN0$RP$urcbMeas" confRev="1" buffered="false" bufTime="100" intgPd="5000">
              <TrgOps dchg="true" period="true" gi="true"/>
              <OptFields seqNum="true" timeStamp="true" dataSet="true" reasonCode="true" configRef="true"/>
              <RptEnabled max="2"/>
            </ReportControl>
            <DOI name="Mod"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI>
            <DOI name="Beh"><DAI name="stVal"><Val>on</Val></DAI></DOI>
            <DOI name="Health"><DAI name="stVal"><Val>Ok</Val></DAI></DOI>
            <DOI name="NamPlt"><DAI name="vendor"><Val>ExampleCorp</Val></DAI><DAI name="swRev"><Val>2.0.0</Val></DAI></DOI>
          </LN0>
          <LN lnClass="LPHD" inst="1" lnType="LPHD_T">
            <DOI name="PhyHealth"><DAI name="stVal"><Val>Ok</Val></DAI></DOI>
          </LN>
          <LN lnClass="XCBR" inst="1" lnType="XCBR_T" desc="QA1 PMT">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI>
          </LN>
          <LN lnClass="CSWI" inst="1" lnType="CSWI_T" desc="QA1 kontrol PMT">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>sbo-with-enhanced-security</Val></DAI><DAI name="sboTimeout"><Val>30000</Val></DAI></DOI>
          </LN>
          <LN lnClass="XSWI" inst="2" lnType="XSWI_T" desc="QB1">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI><DOI name="SwTyp"><DAI name="stVal"><Val>Disconnector</Val></DAI></DOI>
          </LN>
          <LN lnClass="CSWI" inst="2" lnType="CSWI_T" desc="QB1 kontrol">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>sbo-with-enhanced-security</Val></DAI><DAI name="sboTimeout"><Val>30000</Val></DAI></DOI>
          </LN>
          <LN lnClass="XSWI" inst="4" lnType="XSWI_T" desc="QC9">
            <DOI name="Pos"><DAI name="stVal"><Val>off</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI><DOI name="SwTyp"><DAI name="stVal"><Val>Earthing Switch</Val></DAI></DOI>
          </LN>
          <LN lnClass="CSWI" inst="4" lnType="CSWI_T" desc="QC9 kontrol">
            <DOI name="Pos"><DAI name="stVal"><Val>off</Val></DAI><DAI name="ctlModel"><Val>direct-with-enhanced-security</Val></DAI></DOI>
          </LN>
          <LN lnClass="TCTR" inst="1" lnType="TCTR_T"/>
          <LN lnClass="TVTR" inst="1" lnType="TVTR_T"/>
          <LN lnClass="MMXU" inst="1" lnType="MMXU_GI">
            <DOI name="TotW"><SDI name="mag"><DAI name="f"><Val>45.6</Val></DAI></SDI></DOI>
            <DOI name="TotVAr"><SDI name="mag"><DAI name="f"><Val>14.9</Val></DAI></SDI></DOI>
            <DOI name="Hz"><SDI name="mag"><DAI name="f"><Val>50.0</Val></DAI></SDI></DOI>
            <DOI name="PhV"><SDI name="phsA"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>11.6</Val></DAI></SDI></SDI></SDI><SDI name="phsB"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>11.6</Val></DAI></SDI></SDI></SDI><SDI name="phsC"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>11.6</Val></DAI></SDI></SDI></SDI></DOI>
            <DOI name="A"><SDI name="phsA"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>1390</Val></DAI></SDI></SDI></SDI><SDI name="phsB"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>1390</Val></DAI></SDI></SDI></SDI><SDI name="phsC"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>1390</Val></DAI></SDI></SDI></SDI></DOI>
          </LN>
        </LDevice>
        <LDevice inst="F1" desc="Penyulang 1">
          <LN0 lnClass="LLN0" inst="" lnType="LLN0_T">
            <DataSet name="dsStatus"><FCDA ldInst="F1" lnClass="XCBR" lnInst="1" doName="Pos" fc="ST"/><FCDA ldInst="F1" lnClass="XSWI" lnInst="2" doName="Pos" fc="ST"/><FCDA ldInst="F1" lnClass="XSWI" lnInst="4" doName="Pos" fc="ST"/></DataSet>
            <DataSet name="dsMeas"><FCDA ldInst="F1" lnClass="MMXU" lnInst="1" doName="TotW" fc="MX"/><FCDA ldInst="F1" lnClass="MMXU" lnInst="1" doName="TotVAr" fc="MX"/><FCDA ldInst="F1" lnClass="MMXU" lnInst="1" doName="A" fc="MX"/></DataSet>
            <ReportControl name="brcbStatus" datSet="dsStatus" rptID="RTU1F1/LLN0$BR$brcbStatus" confRev="1" buffered="true" bufTime="50" intgPd="0">
              <TrgOps dchg="true" qchg="true" period="false" gi="true"/>
              <OptFields seqNum="true" timeStamp="true" dataSet="true" reasonCode="true" entryID="true" configRef="true"/>
              <RptEnabled max="2"/>
            </ReportControl>
            <ReportControl name="urcbMeas" datSet="dsMeas" rptID="RTU1F1/LLN0$RP$urcbMeas" confRev="1" buffered="false" bufTime="100" intgPd="5000">
              <TrgOps dchg="true" period="true" gi="true"/>
              <OptFields seqNum="true" timeStamp="true" dataSet="true" reasonCode="true" configRef="true"/>
              <RptEnabled max="2"/>
            </ReportControl>
            <DOI name="Mod"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI>
            <DOI name="Beh"><DAI name="stVal"><Val>on</Val></DAI></DOI>
            <DOI name="Health"><DAI name="stVal"><Val>Ok</Val></DAI></DOI>
            <DOI name="NamPlt"><DAI name="vendor"><Val>ExampleCorp</Val></DAI><DAI name="swRev"><Val>2.0.0</Val></DAI></DOI>
          </LN0>
          <LN lnClass="LPHD" inst="1" lnType="LPHD_T">
            <DOI name="PhyHealth"><DAI name="stVal"><Val>Ok</Val></DAI></DOI>
          </LN>
          <LN lnClass="XCBR" inst="1" lnType="XCBR_T" desc="QA1 PMT">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI>
          </LN>
          <LN lnClass="CSWI" inst="1" lnType="CSWI_T" desc="QA1 kontrol PMT">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>sbo-with-enhanced-security</Val></DAI><DAI name="sboTimeout"><Val>30000</Val></DAI></DOI>
          </LN>
          <LN lnClass="XSWI" inst="2" lnType="XSWI_T" desc="QB1">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI><DOI name="SwTyp"><DAI name="stVal"><Val>Disconnector</Val></DAI></DOI>
          </LN>
          <LN lnClass="CSWI" inst="2" lnType="CSWI_T" desc="QB1 kontrol">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>sbo-with-enhanced-security</Val></DAI><DAI name="sboTimeout"><Val>30000</Val></DAI></DOI>
          </LN>
          <LN lnClass="XSWI" inst="4" lnType="XSWI_T" desc="QC9">
            <DOI name="Pos"><DAI name="stVal"><Val>off</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI><DOI name="SwTyp"><DAI name="stVal"><Val>Earthing Switch</Val></DAI></DOI>
          </LN>
          <LN lnClass="CSWI" inst="4" lnType="CSWI_T" desc="QC9 kontrol">
            <DOI name="Pos"><DAI name="stVal"><Val>off</Val></DAI><DAI name="ctlModel"><Val>direct-with-enhanced-security</Val></DAI></DOI>
          </LN>
          <LN lnClass="TCTR" inst="1" lnType="TCTR_T"/>
          <LN lnClass="TVTR" inst="1" lnType="TVTR_T"/>
          <LN lnClass="MMXU" inst="1" lnType="MMXU_GI">
            <DOI name="TotW"><SDI name="mag"><DAI name="f"><Val>12.3</Val></DAI></SDI></DOI>
            <DOI name="TotVAr"><SDI name="mag"><DAI name="f"><Val>3.1</Val></DAI></SDI></DOI>
            <DOI name="Hz"><SDI name="mag"><DAI name="f"><Val>50.0</Val></DAI></SDI></DOI>
            <DOI name="PhV"><SDI name="phsA"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>11.5</Val></DAI></SDI></SDI></SDI><SDI name="phsB"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>11.5</Val></DAI></SDI></SDI></SDI><SDI name="phsC"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>11.5</Val></DAI></SDI></SDI></SDI></DOI>
            <DOI name="A"><SDI name="phsA"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>360</Val></DAI></SDI></SDI></SDI><SDI name="phsB"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>360</Val></DAI></SDI></SDI></SDI><SDI name="phsC"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>360</Val></DAI></SDI></SDI></SDI></DOI>
          </LN>
        </LDevice>
        <LDevice inst="F2" desc="Penyulang 2">
          <LN0 lnClass="LLN0" inst="" lnType="LLN0_T">
            <DataSet name="dsStatus"><FCDA ldInst="F2" lnClass="XCBR" lnInst="1" doName="Pos" fc="ST"/><FCDA ldInst="F2" lnClass="XSWI" lnInst="2" doName="Pos" fc="ST"/><FCDA ldInst="F2" lnClass="XSWI" lnInst="4" doName="Pos" fc="ST"/></DataSet>
            <DataSet name="dsMeas"><FCDA ldInst="F2" lnClass="MMXU" lnInst="1" doName="TotW" fc="MX"/><FCDA ldInst="F2" lnClass="MMXU" lnInst="1" doName="TotVAr" fc="MX"/><FCDA ldInst="F2" lnClass="MMXU" lnInst="1" doName="A" fc="MX"/></DataSet>
            <ReportControl name="brcbStatus" datSet="dsStatus" rptID="RTU1F2/LLN0$BR$brcbStatus" confRev="1" buffered="true" bufTime="50" intgPd="0">
              <TrgOps dchg="true" qchg="true" period="false" gi="true"/>
              <OptFields seqNum="true" timeStamp="true" dataSet="true" reasonCode="true" entryID="true" configRef="true"/>
              <RptEnabled max="2"/>
            </ReportControl>
            <ReportControl name="urcbMeas" datSet="dsMeas" rptID="RTU1F2/LLN0$RP$urcbMeas" confRev="1" buffered="false" bufTime="100" intgPd="5000">
              <TrgOps dchg="true" period="true" gi="true"/>
              <OptFields seqNum="true" timeStamp="true" dataSet="true" reasonCode="true" configRef="true"/>
              <RptEnabled max="2"/>
            </ReportControl>
            <DOI name="Mod"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI>
            <DOI name="Beh"><DAI name="stVal"><Val>on</Val></DAI></DOI>
            <DOI name="Health"><DAI name="stVal"><Val>Ok</Val></DAI></DOI>
            <DOI name="NamPlt"><DAI name="vendor"><Val>ExampleCorp</Val></DAI><DAI name="swRev"><Val>2.0.0</Val></DAI></DOI>
          </LN0>
          <LN lnClass="LPHD" inst="1" lnType="LPHD_T">
            <DOI name="PhyHealth"><DAI name="stVal"><Val>Ok</Val></DAI></DOI>
          </LN>
          <LN lnClass="XCBR" inst="1" lnType="XCBR_T" desc="QA1 PMT">
            <DOI name="Pos"><DAI name="stVal"><Val>off</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI>
          </LN>
          <LN lnClass="CSWI" inst="1" lnType="CSWI_T" desc="QA1 kontrol PMT">
            <DOI name="Pos"><DAI name="stVal"><Val>off</Val></DAI><DAI name="ctlModel"><Val>sbo-with-enhanced-security</Val></DAI><DAI name="sboTimeout"><Val>30000</Val></DAI></DOI>
          </LN>
          <LN lnClass="XSWI" inst="2" lnType="XSWI_T" desc="QB1">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI><DOI name="SwTyp"><DAI name="stVal"><Val>Disconnector</Val></DAI></DOI>
          </LN>
          <LN lnClass="CSWI" inst="2" lnType="CSWI_T" desc="QB1 kontrol">
            <DOI name="Pos"><DAI name="stVal"><Val>on</Val></DAI><DAI name="ctlModel"><Val>sbo-with-enhanced-security</Val></DAI><DAI name="sboTimeout"><Val>30000</Val></DAI></DOI>
          </LN>
          <LN lnClass="XSWI" inst="4" lnType="XSWI_T" desc="QC9">
            <DOI name="Pos"><DAI name="stVal"><Val>off</Val></DAI><DAI name="ctlModel"><Val>status-only</Val></DAI></DOI><DOI name="SwTyp"><DAI name="stVal"><Val>Earthing Switch</Val></DAI></DOI>
          </LN>
          <LN lnClass="CSWI" inst="4" lnType="CSWI_T" desc="QC9 kontrol">
            <DOI name="Pos"><DAI name="stVal"><Val>off</Val></DAI><DAI name="ctlModel"><Val>direct-with-enhanced-security</Val></DAI></DOI>
          </LN>
          <LN lnClass="TCTR" inst="1" lnType="TCTR_T"/>
          <LN lnClass="TVTR" inst="1" lnType="TVTR_T"/>
          <LN lnClass="MMXU" inst="1" lnType="MMXU_GI">
            <DOI name="TotW"><SDI name="mag"><DAI name="f"><Val>0.0</Val></DAI></SDI></DOI>
            <DOI name="TotVAr"><SDI name="mag"><DAI name="f"><Val>0.0</Val></DAI></SDI></DOI>
            <DOI name="Hz"><SDI name="mag"><DAI name="f"><Val>50.0</Val></DAI></SDI></DOI>
            <DOI name="PhV"><SDI name="phsA"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>11.5</Val></DAI></SDI></SDI></SDI><SDI name="phsB"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>11.5</Val></DAI></SDI></SDI></SDI><SDI name="phsC"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>11.5</Val></DAI></SDI></SDI></SDI></DOI>
            <DOI name="A"><SDI name="phsA"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>0</Val></DAI></SDI></SDI></SDI><SDI name="phsB"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>0</Val></DAI></SDI></SDI></SDI><SDI name="phsC"><SDI name="cVal"><SDI name="mag"><DAI name="f"><Val>0</Val></DAI></SDI></SDI></SDI></DOI>
          </LN>
        </LDevice>
      </Server>
    </AccessPoint>
  </IED>
  <DataTypeTemplates>
    <LNodeType id="LLN0_T" lnClass="LLN0">
      <DO name="Mod" type="ENC_Mod"/>
      <DO name="Beh" type="ENS_Beh"/>
      <DO name="Health" type="ENS_Health"/>
      <DO name="NamPlt" type="LPL_T"/>
    </LNodeType>
    <LNodeType id="LPHD_T" lnClass="LPHD">
      <DO name="PhyHealth" type="ENS_Health"/>
      <DO name="Proxy" type="SPS_T"/>
    </LNodeType>
    <LNodeType id="XCBR_T" lnClass="XCBR">
      <DO name="Beh" type="ENS_Beh"/>
      <DO name="Loc" type="SPS_T"/>
      <DO name="OpCnt" type="INS_T"/>
      <DO name="Pos" type="DPC_T"/>
      <DO name="BlkOpn" type="SPC_T"/>
      <DO name="BlkCls" type="SPC_T"/>
    </LNodeType>
    <LNodeType id="CSWI_T" lnClass="CSWI">
      <DO name="Beh" type="ENS_Beh"/>
      <DO name="Pos" type="DPC_T"/>
    </LNodeType>
    <LNodeType id="GGIO_T" lnClass="GGIO">
      <DO name="Beh" type="ENS_Beh"/>
      <DO name="Ind1" type="SPS_T"/>
      <DO name="Ind2" type="SPS_T"/>
      <DO name="SPCSO1" type="SPC_T"/>
    </LNodeType>
    <LNodeType id="MMXU_T" lnClass="MMXU">
      <DO name="Beh" type="ENS_Beh"/>
      <DO name="TotW" type="MV_T"/>
      <DO name="Hz" type="MV_T"/>
      <DO name="PhV" type="WYE_T"/>
      <DO name="A" type="WYE_T"/>
    </LNodeType>

    <LNodeType id="XSWI_T" lnClass="XSWI">
      <DO name="Beh" type="ENS_Beh"/>
      <DO name="Loc" type="SPS_T"/>
      <DO name="OpCnt" type="INS_T"/>
      <DO name="SwTyp" type="ENS_SwTyp"/>
      <DO name="Pos" type="DPC_T"/>
      <DO name="BlkOpn" type="SPC_T"/>
      <DO name="BlkCls" type="SPC_T"/>
    </LNodeType>
    <LNodeType id="TCTR_T" lnClass="TCTR">
      <DO name="Beh" type="ENS_Beh"/>
    </LNodeType>
    <LNodeType id="TVTR_T" lnClass="TVTR">
      <DO name="Beh" type="ENS_Beh"/>
    </LNodeType>
    <LNodeType id="MMXU_GI" lnClass="MMXU">
      <DO name="Beh" type="ENS_Beh"/>
      <DO name="TotW" type="MV_T"/>
      <DO name="TotVAr" type="MV_T"/>
      <DO name="Hz" type="MV_T"/>
      <DO name="PhV" type="WYE_T"/>
      <DO name="A" type="WYE_T"/>
    </LNodeType>

    <DOType id="ENS_SwTyp" cdc="ENS">
      <DA name="stVal" fc="ST" bType="Enum" type="SwitchFunctionKind" dchg="true"/>
      <DA name="q" fc="ST" bType="Quality" qchg="true"/>
      <DA name="t" fc="ST" bType="Timestamp"/>
    </DOType>
    <DOType id="ENC_Mod" cdc="ENC">
      <DA name="stVal" fc="ST" bType="Enum" type="Beh" dchg="true"/>
      <DA name="q" fc="ST" bType="Quality" qchg="true"/>
      <DA name="t" fc="ST" bType="Timestamp"/>
      <DA name="ctlModel" fc="CF" bType="Enum" type="ctlModel"/>
    </DOType>
    <DOType id="ENS_Beh" cdc="ENS">
      <DA name="stVal" fc="ST" bType="Enum" type="Beh" dchg="true"/>
      <DA name="q" fc="ST" bType="Quality" qchg="true"/>
      <DA name="t" fc="ST" bType="Timestamp"/>
    </DOType>
    <DOType id="ENS_Health" cdc="ENS">
      <DA name="stVal" fc="ST" bType="Enum" type="Health" dchg="true"/>
      <DA name="q" fc="ST" bType="Quality" qchg="true"/>
      <DA name="t" fc="ST" bType="Timestamp"/>
    </DOType>
    <DOType id="LPL_T" cdc="LPL">
      <DA name="vendor" fc="DC" bType="VisString255"/>
      <DA name="swRev" fc="DC" bType="VisString255"/>
      <DA name="configRev" fc="DC" bType="VisString255"><Val>1</Val></DA>
    </DOType>
    <DOType id="SPS_T" cdc="SPS">
      <DA name="stVal" fc="ST" bType="BOOLEAN" dchg="true"/>
      <DA name="q" fc="ST" bType="Quality" qchg="true"/>
      <DA name="t" fc="ST" bType="Timestamp"/>
    </DOType>
    <DOType id="INS_T" cdc="INS">
      <DA name="stVal" fc="ST" bType="INT32" dchg="true"/>
      <DA name="q" fc="ST" bType="Quality" qchg="true"/>
      <DA name="t" fc="ST" bType="Timestamp"/>
    </DOType>
    <DOType id="DPC_T" cdc="DPC">
      <DA name="SBOw" fc="CO" bType="Struct" type="DPCOperate"/>
      <DA name="Oper" fc="CO" bType="Struct" type="DPCOperate"/>
      <DA name="Cancel" fc="CO" bType="Struct" type="DPCCancel"/>
      <DA name="origin" fc="ST" bType="Struct" type="Originator"/>
      <DA name="ctlNum" fc="ST" bType="INT8U"/>
      <DA name="stVal" fc="ST" bType="Dbpos" dchg="true"/>
      <DA name="q" fc="ST" bType="Quality" qchg="true"/>
      <DA name="t" fc="ST" bType="Timestamp"/>
      <DA name="ctlModel" fc="CF" bType="Enum" type="ctlModel"/>
      <DA name="sboTimeout" fc="CF" bType="INT32U"/>
    </DOType>
    <DOType id="SPC_T" cdc="SPC">
      <DA name="Oper" fc="CO" bType="Struct" type="SPCOperate"/>
      <DA name="origin" fc="ST" bType="Struct" type="Originator"/>
      <DA name="ctlNum" fc="ST" bType="INT8U"/>
      <DA name="stVal" fc="ST" bType="BOOLEAN" dchg="true"/>
      <DA name="q" fc="ST" bType="Quality" qchg="true"/>
      <DA name="t" fc="ST" bType="Timestamp"/>
      <DA name="ctlModel" fc="CF" bType="Enum" type="ctlModel"/>
    </DOType>
    <DOType id="MV_T" cdc="MV">
      <DA name="mag" fc="MX" bType="Struct" type="AnalogueValue_T" dchg="true"/>
      <DA name="q" fc="MX" bType="Quality" qchg="true"/>
      <DA name="t" fc="MX" bType="Timestamp"/>
      <DA name="units" fc="CF" bType="Struct" type="Unit_T"/>
    </DOType>
    <DOType id="CMV_T" cdc="CMV">
      <DA name="cVal" fc="MX" bType="Struct" type="Vector_T" dchg="true"/>
      <DA name="q" fc="MX" bType="Quality" qchg="true"/>
      <DA name="t" fc="MX" bType="Timestamp"/>
    </DOType>
    <DOType id="WYE_T" cdc="WYE">
      <SDO name="phsA" type="CMV_T"/>
      <SDO name="phsB" type="CMV_T"/>
      <SDO name="phsC" type="CMV_T"/>
    </DOType>

    <DAType id="AnalogueValue_T">
      <BDA name="f" bType="FLOAT32"/>
    </DAType>
    <DAType id="Vector_T">
      <BDA name="mag" bType="Struct" type="AnalogueValue_T"/>
      <BDA name="ang" bType="Struct" type="AnalogueValue_T"/>
    </DAType>
    <DAType id="Unit_T">
      <BDA name="SIUnit" bType="Enum" type="SIUnit"/>
    </DAType>
    <DAType id="Originator">
      <BDA name="orCat" bType="Enum" type="orCategory"/>
      <BDA name="orIdent" bType="Octet64"/>
    </DAType>
    <DAType id="DPCOperate">
      <BDA name="ctlVal" bType="BOOLEAN"/>
      <BDA name="origin" bType="Struct" type="Originator"/>
      <BDA name="ctlNum" bType="INT8U"/>
      <BDA name="T" bType="Timestamp"/>
      <BDA name="Test" bType="BOOLEAN"/>
      <BDA name="Check" bType="Check"/>
    </DAType>
    <DAType id="DPCCancel">
      <BDA name="ctlVal" bType="BOOLEAN"/>
      <BDA name="origin" bType="Struct" type="Originator"/>
      <BDA name="ctlNum" bType="INT8U"/>
      <BDA name="T" bType="Timestamp"/>
      <BDA name="Test" bType="BOOLEAN"/>
    </DAType>
    <DAType id="SPCOperate">
      <BDA name="ctlVal" bType="BOOLEAN"/>
      <BDA name="origin" bType="Struct" type="Originator"/>
      <BDA name="ctlNum" bType="INT8U"/>
      <BDA name="T" bType="Timestamp"/>
      <BDA name="Test" bType="BOOLEAN"/>
      <BDA name="Check" bType="Check"/>
    </DAType>

    <EnumType id="SwitchFunctionKind">
      <EnumVal ord="1">Load Break</EnumVal>
      <EnumVal ord="2">Disconnector</EnumVal>
      <EnumVal ord="3">Earthing Switch</EnumVal>
      <EnumVal ord="4">High Speed Earthing Switch</EnumVal>
    </EnumType>
    <EnumType id="Beh">
      <EnumVal ord="1">on</EnumVal>
      <EnumVal ord="2">blocked</EnumVal>
      <EnumVal ord="3">test</EnumVal>
      <EnumVal ord="4">test/blocked</EnumVal>
      <EnumVal ord="5">off</EnumVal>
    </EnumType>
    <EnumType id="Health">
      <EnumVal ord="1">Ok</EnumVal>
      <EnumVal ord="2">Warning</EnumVal>
      <EnumVal ord="3">Alarm</EnumVal>
    </EnumType>
    <EnumType id="ctlModel">
      <EnumVal ord="0">status-only</EnumVal>
      <EnumVal ord="1">direct-with-normal-security</EnumVal>
      <EnumVal ord="2">sbo-with-normal-security</EnumVal>
      <EnumVal ord="3">direct-with-enhanced-security</EnumVal>
      <EnumVal ord="4">sbo-with-enhanced-security</EnumVal>
    </EnumType>
    <EnumType id="orCategory">
      <EnumVal ord="0">not-supported</EnumVal>
      <EnumVal ord="1">bay-control</EnumVal>
      <EnumVal ord="2">station-control</EnumVal>
      <EnumVal ord="3">remote-control</EnumVal>
      <EnumVal ord="4">automatic-bay</EnumVal>
      <EnumVal ord="5">automatic-station</EnumVal>
      <EnumVal ord="6">automatic-remote</EnumVal>
      <EnumVal ord="7">maintenance</EnumVal>
      <EnumVal ord="8">process</EnumVal>
    </EnumType>
    <EnumType id="SIUnit">
      <EnumVal ord="29">V</EnumVal>
      <EnumVal ord="5">A</EnumVal>
      <EnumVal ord="33">Hz</EnumVal>
      <EnumVal ord="62">W</EnumVal>
    </EnumType>
  </DataTypeTemplates>
</SCL>
