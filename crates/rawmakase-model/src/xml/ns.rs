//! XMP namespace URIs, and the headers that mark XMP in a JPEG segment.

pub const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
/// Of `xml:lang`.
pub const XML: &str = "http://www.w3.org/XML/1998/namespace";
/// Camera Raw settings (`crs:`).
pub const CRS: &str = "http://ns.adobe.com/camera-raw-settings/1.0/";
pub const XMP: &str = "http://ns.adobe.com/xap/1.0/";
pub const XMP_MM: &str = "http://ns.adobe.com/xap/1.0/mm/";
pub const XMP_NOTE: &str = "http://ns.adobe.com/xmp/note/";
/// XMP Dynamic Media (`xmpDM:`), of Lightroom Classic's pick/reject flag (`xmpDM:pick`).
pub const XMP_DM: &str = "http://ns.adobe.com/xmp/1.0/DynamicMedia/";
pub const DC: &str = "http://purl.org/dc/elements/1.1/";
pub const PHOTOSHOP: &str = "http://ns.adobe.com/photoshop/1.0/";
/// IPTC Core (`Iptc4xmpCore:`), of a photo's sublocation.
pub const IPTC_CORE: &str = "http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/";
pub const EXIF: &str = "http://ns.adobe.com/exif/1.0/";
pub const TIFF: &str = "http://ns.adobe.com/tiff/1.0/";
pub const AUX: &str = "http://ns.adobe.com/exif/1.0/aux/";
pub const LR: &str = "http://ns.adobe.com/lightroom/1.0/";
pub const DIGIKAM: &str = "http://www.digikam.org/ns/1.0/";
pub const MICROSOFT_PHOTO: &str = "http://ns.microsoft.com/photo/1.0";
pub const MEDIA_PRO: &str = "http://ns.iview-multimedia.com/mediapro/1.0/";
pub const ACDSEE: &str = "http://ns.acdsee.com/iptc/1.0/";
/// Metadata Working Group regions (`mwg-rs:`): faces and other areas of a photo.
pub const MWG_RS: &str = "http://www.metadataworkinggroup.com/schemas/regions/";
/// The XMP area structure (`stArea:`) a region's area is written with.
pub const ST_AREA: &str = "http://ns.adobe.com/xmp/sType/Area#";
/// The XMP dimensions structure (`stDim:`).
pub const ST_DIM: &str = "http://ns.adobe.com/xap/1.0/sType/Dimensions#";
/// RAWmakase's own settings (`rawmakase:`), which Camera Raw doesn't read: the
/// Lensfun lens an edit chose, by its identity only.
pub const RAWMAKASE: &str = "https://rawmakase.com/ns/xmp/1.0/";
/// Of an Adobe lens profile's camera models (`stCamera:`).
pub const ST_CAMERA: &str = "http://ns.adobe.com/photoshop/1.0/camera-profile";

/// What starts a JPEG APP1 segment holding the standard XMP packet.
pub const JPEG_HEADER: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
/// What starts each APP1 segment of ExtendedXMP.
pub const JPEG_EXTENDED_HEADER: &[u8] = b"http://ns.adobe.com/xmp/extension/\0";
