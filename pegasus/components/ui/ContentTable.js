export default function ContentTable({ node: _node, viewportProps = {}, ...tableProps }) {
	const { className, ...viewportAttributes } = viewportProps;

	return (
		<div className={className ? `content-table-scroll ${className}` : "content-table-scroll"} tabIndex={0} {...viewportAttributes}>
			<table {...tableProps} />
		</div>
	);
}