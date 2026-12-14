use pyo3::create_exception;
use pyo3::exceptions::{PyException, PyUserWarning};

create_exception!(rattler.exceptions, InvalidVersionError, PyException);
create_exception!(rattler.exceptions, VirtualPackageOverrideError, PyException);
create_exception!(rattler.exceptions, InvalidVersionSpecError, PyException);
create_exception!(rattler.exceptions, InvalidMatchSpecError, PyException);
create_exception!(rattler.exceptions, CanonicalMatchSpecError, PyException);
create_exception!(rattler.exceptions, InvalidPackageNameError, PyException);
create_exception!(
    rattler.exceptions,
    PackageNameMatcherParseError,
    PyException
);
create_exception!(rattler.exceptions, InvalidUrlError, PyException);
create_exception!(rattler.exceptions, InvalidChannelError, PyException);
create_exception!(rattler.exceptions, ActivationError, PyException);
create_exception!(rattler.exceptions, ParseSubdirError, PyException);
create_exception!(rattler.exceptions, ParseArchError, PyException);
create_exception!(rattler.exceptions, FetchRepoDataError, PyException);
create_exception!(rattler.exceptions, CacheDirError, PyException);
create_exception!(rattler.exceptions, DetectVirtualPackageError, PyException);
create_exception!(rattler.exceptions, IoError, PyException);
create_exception!(rattler.exceptions, SolverError, PyException);
create_exception!(rattler.exceptions, TransactionError, PyException);
create_exception!(rattler.exceptions, LinkError, PyException);
create_exception!(rattler.exceptions, ConvertSubdirError, PyException);
create_exception!(rattler.exceptions, VersionBumpError, PyException);
create_exception!(rattler.exceptions, VersionExtendError, PyException);
create_exception!(rattler.exceptions, ParseCondaLockError, PyException);
create_exception!(rattler.exceptions, ConversionError, PyException);
create_exception!(rattler.exceptions, RequirementError, PyException);
create_exception!(rattler.exceptions, EnvironmentCreationError, PyException);
create_exception!(rattler.exceptions, LockFileError, PyException);
create_exception!(rattler.exceptions, ExtractError, PyException);
create_exception!(rattler.exceptions, ActivationScriptFormatError, PyException);
create_exception!(rattler.exceptions, GatewayError, PyException);
create_exception!(rattler.exceptions, GatewayWarning, PyUserWarning);
create_exception!(rattler.exceptions, InstallerError, PyException);
create_exception!(rattler.exceptions, AttestationError, PyException);
create_exception!(
    rattler.exceptions,
    ParseExplicitEnvironmentSpecError,
    PyException
);
create_exception!(rattler.exceptions, ValidatePackageRecordsError, PyException);
create_exception!(rattler.exceptions, AuthenticationStorageError, PyException);
create_exception!(rattler.exceptions, ShellError, PyException);
create_exception!(rattler.exceptions, InvalidHeaderNameError, PyException);
create_exception!(rattler.exceptions, InvalidHeaderValueError, PyException);
create_exception!(rattler.exceptions, ConfigError, PyException);
