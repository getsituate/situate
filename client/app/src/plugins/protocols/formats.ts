import type { ProtocolCall } from "./transport";

export interface XmlAttribute {
  name: string;
  namespace?: string;
  value: string;
}

export interface XmlElement {
  name: string;
  namespace?: string;
  attributes?: XmlAttribute[];
  children?: (XmlElement | string)[];
}

export interface FormatParameter {
  name: string;
  values: string[];
}

export interface FormatProperty {
  name: string;
  group?: string;
  parameters?: FormatParameter[];
  value: string;
}

export interface ICalendarComponent {
  name: string;
  properties?: FormatProperty[];
  components?: ICalendarComponent[];
}

export interface VCardDocument {
  name: "VCARD";
  properties: FormatProperty[];
}

export interface Services {
  readonly xml: {
    parse(source: string): Promise<XmlElement>;
    stringify(root: XmlElement): Promise<string>;
  };
  readonly icalendar: {
    parse(source: string): Promise<ICalendarComponent>;
    stringify(document: ICalendarComponent): Promise<string>;
  };
  readonly vcard: {
    parse(source: string): Promise<VCardDocument>;
    stringify(document: VCardDocument): Promise<string>;
  };
}

export function create(call: ProtocolCall): Services {
  return {
    xml: {
      parse: (source) => call<XmlElement>("xml.parse", { source }),
      stringify: (root) => call<string>("xml.stringify", { root }),
    },
    icalendar: {
      parse: (source) =>
        call<ICalendarComponent>("icalendar.parse", { source }),
      stringify: (document) =>
        call<string>("icalendar.stringify", { document }),
    },
    vcard: {
      parse: (source) => call<VCardDocument>("vcard.parse", { source }),
      stringify: (document) => call<string>("vcard.stringify", { document }),
    },
  };
}
