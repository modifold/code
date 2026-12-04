import ReactMarkdown from "react-markdown";
import ContentTable from "@/components/ui/ContentTable";

export default function Markdown({ components, ...props }) {
	return <ReactMarkdown {...props} components={{ table: ContentTable, ...components }} />;
}